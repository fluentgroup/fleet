//! RelayRunner credentials and active workload mapping.

use std::sync::Arc;

use futures::future::BoxFuture;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::engine::SecretStore;
use crate::model::{Observations, RelayRunnerJobView, RelayRunnerView};

pub const API_BASE: &str = "https://api.relayrunner.dev/api";
pub const ACCESS_TOKEN_ENV: &str = "FLEET_RELAYRUNNER_ACCESS_TOKEN";
pub const WORKSPACE_ENV: &str = "FLEET_RELAYRUNNER_WORKSPACE";
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const STALE_AFTER: chrono::TimeDelta = chrono::TimeDelta::seconds(60);

/// Supplies a current RelayRunner access token for one workspace.
///
/// Implementations may refresh an OAuth grant before returning. Tokens are
/// consumed for one poll and are never stored in Fleet observations or views.
pub trait RelayRunnerTokenSource: Send + Sync {
    fn access_token(&self, workspace: String) -> BoxFuture<'static, Result<Option<String>, String>>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayRunnerError {
    #[error("RelayRunner rejected the token (401). Reconnect the workspace.")]
    Unauthorized,
    #[error("RelayRunner refused access (403). Reconnect or select another workspace.")]
    Forbidden,
    #[error("RelayRunner returned HTTP {0}.")]
    Http(u16),
    #[error("RelayRunner network error: {0}")]
    Network(String),
    #[error("Unexpected RelayRunner response: {0}")]
    Decode(String),
}

/// Lists RelayRunner machines for one authorised workspace.
pub trait RelayRunnerSource: Send + Sync {
    fn machines(
        &self,
        workspace: String,
        access_token: String,
    ) -> BoxFuture<'static, Result<Vec<crate::model::RelayRunnerMachine>, RelayRunnerError>>;
}

pub struct RelayRunnerClient {
    http: reqwest::Client,
    api_base: String,
}

impl std::fmt::Debug for RelayRunnerClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayRunnerClient")
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

impl RelayRunnerClient {
    pub fn new(api_base: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("RelayRunner HTTP client configuration is valid"),
            api_base: api_base.trim_end_matches('/').to_string(),
        }
    }

    async fn machines_request(
        &self,
        workspace: &str,
        access_token: &str,
    ) -> Result<serde_json::Value, RelayRunnerError> {
        let mut response = self
            .http
            .get(format!("{}/machines", self.api_base))
            .header("x-relayrunner-workspace", workspace)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|error| RelayRunnerError::Network(error.without_url().to_string()))?;
        let status = response.status();
        match status {
            StatusCode::UNAUTHORIZED => Err(RelayRunnerError::Unauthorized),
            StatusCode::FORBIDDEN => Err(RelayRunnerError::Forbidden),
            status if !status.is_success() => Err(RelayRunnerError::Http(status.as_u16())),
            _ => {
                let mut body = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|error| RelayRunnerError::Network(error.without_url().to_string()))?
                {
                    if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                        return Err(RelayRunnerError::Decode("response exceeded 2 MiB".into()));
                    }
                    body.extend_from_slice(&chunk);
                }
                serde_json::from_slice(&body).map_err(|error| RelayRunnerError::Decode(error.to_string()))
            }
        }
    }
}

impl RelayRunnerSource for RelayRunnerClient {
    fn machines(
        &self,
        workspace: String,
        access_token: String,
    ) -> BoxFuture<'static, Result<Vec<crate::model::RelayRunnerMachine>, RelayRunnerError>> {
        let client = self.http.clone();
        let api_base = self.api_base.clone();
        Box::pin(async move {
            let source = Self { http: client, api_base };
            let payload = source.machines_request(&workspace, &access_token).await?;
            decode_machines(payload)
        })
    }
}

#[derive(Deserialize)]
struct MachinesResponse {
    machines: Vec<ApiMachine>,
}

#[derive(Deserialize)]
struct ApiMachine {
    id: String,
    status: ApiMachineStatus,
    #[serde(default)]
    jobs: Vec<ApiJob>,
}

#[derive(Deserialize)]
struct ApiMachineStatus {
    online: bool,
    running: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiJob {
    repository: String,
    workflow: Option<String>,
    name: String,
    url: String,
    started_at: Option<String>,
}

fn decode_machines(payload: serde_json::Value) -> Result<Vec<crate::model::RelayRunnerMachine>, RelayRunnerError> {
    let response: MachinesResponse = serde_json::from_value(payload)
        .map_err(|error| RelayRunnerError::Decode(format!("invalid machines response: {error}")))?;
    response
        .machines
        .into_iter()
        .map(|machine| {
            if machine.jobs.len() > usize::try_from(machine.status.running).unwrap_or(usize::MAX) {
                return Err(RelayRunnerError::Decode(
                    "machine returned more job rows than its running count".into(),
                ));
            }
            let jobs = machine
                .jobs
                .into_iter()
                .map(|job| {
                    let id = canonical_job_id(&job.url).ok_or_else(|| {
                        RelayRunnerError::Decode("job URL is not a canonical GitHub Actions job URL".into())
                    })?;
                    let started_at = job
                        .started_at
                        .map(|value| {
                            chrono::DateTime::parse_from_rfc3339(&value)
                                .map(|value| value.with_timezone(&chrono::Utc))
                                .map_err(|_| RelayRunnerError::Decode("job startedAt is not an ISO timestamp".into()))
                        })
                        .transpose()?;
                    Ok(crate::model::RelayRunnerJob {
                        id,
                        repository: Some(job.repository),
                        workflow: job.workflow,
                        name: Some(job.name),
                        status: "in_progress".into(),
                        started_at,
                        url: Some(job.url),
                    })
                })
                .collect::<Result<Vec<_>, RelayRunnerError>>()?;
            Ok(crate::model::RelayRunnerMachine {
                id: machine.id,
                online: machine.status.online,
                running: machine.status.running,
                jobs,
            })
        })
        .collect()
}

fn canonical_job_id(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let segments = url.path_segments()?.collect::<Vec<_>>();
    let [.., marker, id] = segments.as_slice() else {
        return None;
    };
    (marker == &"job" && !id.is_empty() && id.chars().all(|character| character.is_ascii_digit()))
        .then(|| (*id).to_string())
}

pub(crate) struct StoredRelayRunnerTokens {
    secrets: Arc<dyn SecretStore>,
}

impl std::fmt::Debug for StoredRelayRunnerTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredRelayRunnerTokens").finish_non_exhaustive()
    }
}

impl StoredRelayRunnerTokens {
    pub(crate) fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }
}

impl RelayRunnerTokenSource for StoredRelayRunnerTokens {
    fn access_token(&self, workspace: String) -> BoxFuture<'static, Result<Option<String>, String>> {
        let secrets = self.secrets.clone();
        Box::pin(async move {
            let scoped_workspace = std::env::var(WORKSPACE_ENV).unwrap_or_default();
            if scoped_workspace == workspace
                && let Ok(token) = std::env::var(ACCESS_TOKEN_ENV)
                && !token.trim().is_empty()
            {
                return Ok(Some(token));
            }
            tokio::task::spawn_blocking(move || secrets.get(&format!("relayrunner:{workspace}")))
                .await
                .map_err(|error| format!("Reading the RelayRunner credential stopped unexpectedly: {error}"))?
        })
    }
}

pub(crate) fn view_for_host(
    workspace: Option<&str>,
    machine_id: Option<&str>,
    observations: &Observations,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<RelayRunnerView> {
    let workspace = workspace?;
    let machine_id = machine_id?;
    let Some(observation) = observations.relayrunner.get(workspace) else {
        return Some(RelayRunnerView::Pending {
            workspace: workspace.to_string(),
        });
    };
    let Some(machines) = &observation.machines else {
        return Some(RelayRunnerView::Unavailable {
            workspace: workspace.to_string(),
            as_of: observation.error.as_ref().map(|error| error.at),
            detail: observation.error.as_ref().map_or_else(
                || "RelayRunner has not returned a machine listing.".into(),
                |error| error.value.clone(),
            ),
        });
    };
    if now - machines.at > STALE_AFTER {
        return Some(RelayRunnerView::Unavailable {
            workspace: workspace.to_string(),
            as_of: Some(machines.at),
            detail: "No recent RelayRunner update.".into(),
        });
    }
    let Some(machine) = machines.value.iter().find(|machine| machine.id == machine_id) else {
        return Some(RelayRunnerView::Unavailable {
            workspace: workspace.to_string(),
            as_of: Some(machines.at),
            detail: "RelayRunner did not return the mapped machine.".into(),
        });
    };
    if !machine.online {
        return Some(RelayRunnerView::Unavailable {
            workspace: workspace.to_string(),
            as_of: Some(machines.at),
            detail: "RelayRunner reports this machine offline.".into(),
        });
    }
    let jobs = machine
        .jobs
        .iter()
        .map(|job| RelayRunnerJobView {
            id: job.id.clone(),
            repository: job.repository.clone(),
            workflow: job.workflow.clone(),
            name: job.name.clone(),
            status: job.status.clone(),
            started_at: job.started_at,
            url: job.url.clone(),
        })
        .collect::<Vec<_>>();
    if machine.running == 0 {
        Some(RelayRunnerView::Idle {
            workspace: workspace.to_string(),
            as_of: machines.at,
        })
    } else {
        Some(RelayRunnerView::Active {
            workspace: workspace.to_string(),
            as_of: machines.at,
            running: machine.running,
            jobs,
        })
    }
}

pub(crate) fn view_for_inventory_host(
    host: Option<&crate::desired::model::Host>,
    observations: &Observations,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<RelayRunnerView> {
    let host = host.filter(|host| host.enabled)?;
    view_for_host(
        host.relayrunner_workspace.as_deref(),
        host.relayrunner_machine_id.as_deref(),
        observations,
        now,
    )
}

#[cfg(test)]
mod tests {
    use axum::Json;
    use axum::extract::Request;
    use axum::response::Redirect;
    use axum::routing::get;
    use chrono::{TimeZone as _, Utc};

    use super::*;
    use crate::model::{RelayRunnerJob, RelayRunnerMachine, RelayRunnerObservation, Timed};

    fn job(name: &str, status: &str) -> RelayRunnerJob {
        RelayRunnerJob {
            id: format!("job-{name}"),
            repository: Some("example/repository".into()),
            workflow: Some("CI".into()),
            name: Some(name.into()),
            status: status.into(),
            started_at: None,
            url: Some(format!("https://example.invalid/jobs/{name}")),
        }
    }

    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 7, 1, 2, 13).unwrap()
    }

    fn observations(machine_id: &str, online: bool, jobs: Vec<RelayRunnerJob>) -> Observations {
        let mut observations = Observations::default();
        observations.relayrunner.insert(
            "workspace-a".into(),
            RelayRunnerObservation {
                machines: Some(Timed::new(
                    Utc.with_ymd_and_hms(2026, 12, 7, 1, 2, 3).unwrap(),
                    vec![RelayRunnerMachine {
                        id: machine_id.into(),
                        online,
                        running: u32::try_from(jobs.len()).expect("test jobs fit in u32"),
                        jobs,
                    }],
                )),
                error: None,
            },
        );
        observations
    }

    #[test]
    fn concurrent_jobs_transition_to_one_then_clear_when_completed() {
        let mut observations = observations(
            "machine-1",
            true,
            vec![job("first", "in_progress"), job("second", "in_progress")],
        );
        let view = view_for_host(Some("workspace-a"), Some("machine-1"), &observations, now()).unwrap();
        assert!(matches!(view, RelayRunnerView::Active { ref jobs, .. } if jobs.len() == 2));

        observations
            .relayrunner
            .get_mut("workspace-a")
            .expect("workspace exists")
            .machines
            .as_mut()
            .expect("machine listing exists")
            .value[0]
            .jobs
            .remove(0);
        let view = view_for_host(Some("workspace-a"), Some("machine-1"), &observations, now()).unwrap();
        assert_eq!(
            view,
            RelayRunnerView::Active {
                workspace: "workspace-a".into(),
                as_of: Utc.with_ymd_and_hms(2026, 12, 7, 1, 2, 3).unwrap(),
                running: 2,
                jobs: vec![RelayRunnerJobView {
                    id: "job-second".into(),
                    repository: Some("example/repository".into()),
                    workflow: Some("CI".into()),
                    name: Some("second".into()),
                    status: "in_progress".into(),
                    started_at: None,
                    url: Some("https://example.invalid/jobs/second".into()),
                }],
            }
        );

        observations
            .relayrunner
            .get_mut("workspace-a")
            .expect("workspace exists")
            .machines
            .as_mut()
            .expect("machine listing exists")
            .value[0]
            .jobs[0]
            .status = "completed".into();
        observations
            .relayrunner
            .get_mut("workspace-a")
            .expect("workspace exists")
            .machines
            .as_mut()
            .expect("machine listing exists")
            .value[0]
            .running = 0;
        assert!(matches!(
            view_for_host(Some("workspace-a"), Some("machine-1"), &observations, now()),
            Some(RelayRunnerView::Idle { .. })
        ));
    }

    #[test]
    fn official_machine_shape_preserves_concurrency_and_canonical_job_ids() {
        let machines = decode_machines(serde_json::json!({
            "others": [],
            "machines": [{
                "id": "machine-1",
                "status": { "online": true, "state": "busy", "slots": 2, "running": 2 },
                "jobs": [
                    {
                        "repository": "example/repository",
                        "workflow": "CI",
                        "name": "first",
                        "url": "https://github.com/example/repository/actions/runs/10/job/101",
                        "startedAt": "2026-12-07T01:02:03.000Z"
                    },
                    {
                        "repository": "example/repository",
                        "workflow": null,
                        "name": "second",
                        "url": "https://github.com/example/repository/actions/runs/10/job/102",
                        "startedAt": null
                    }
                ],
                "job": null
            }, {
                "id": "machine-2",
                "status": { "online": true, "state": "busy", "slots": 2, "running": 2 },
                "jobs": []
            }]
        }))
        .expect("official shape decodes");
        assert_eq!(machines.len(), 2);
        assert_eq!(machines[0].running, 2);
        assert_eq!(
            machines[0].jobs.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(),
            ["101", "102"]
        );
        assert_eq!(machines[1].running, 2);
        assert!(machines[1].jobs.is_empty());
    }

    #[test]
    fn offline_stale_and_different_machines_do_not_claim_work() {
        assert!(matches!(
            view_for_host(Some("workspace-a"), Some("machine-1"), &Observations::default(), now()),
            Some(RelayRunnerView::Pending { .. })
        ));
        assert_eq!(view_for_host(None, None, &Observations::default(), now()), None);

        let offline = observations("machine-1", false, vec![job("job", "in_progress")]);
        assert!(matches!(
            view_for_host(Some("workspace-a"), Some("machine-1"), &offline, now()),
            Some(RelayRunnerView::Unavailable { .. })
        ));

        let different = observations("machine-2", true, vec![job("job", "in_progress")]);
        assert!(matches!(
            view_for_host(Some("workspace-a"), Some("machine-1"), &different, now()),
            Some(RelayRunnerView::Unavailable { .. })
        ));

        let mut partial = observations("machine-1", true, Vec::new());
        partial
            .relayrunner
            .get_mut("workspace-a")
            .expect("workspace exists")
            .machines
            .as_mut()
            .expect("machine listing exists")
            .value[0]
            .running = 2;
        assert!(matches!(
            view_for_host(Some("workspace-a"), Some("machine-1"), &partial, now()),
            Some(RelayRunnerView::Active { running: 2, ref jobs, .. }) if jobs.is_empty()
        ));

        let stale = observations("machine-1", true, vec![job("job", "in_progress")]);
        let after_sleep = Utc.with_ymd_and_hms(2026, 12, 7, 1, 3, 4).unwrap();
        assert!(matches!(
            view_for_host(Some("workspace-a"), Some("machine-1"), &stale, after_sleep),
            Some(RelayRunnerView::Unavailable { ref detail, .. }) if detail == "No recent RelayRunner update."
        ));

        let mut failed = observations("machine-1", true, vec![job("job", "in_progress")]);
        failed.relayrunner.get_mut("workspace-a").unwrap().machines = None;
        assert!(matches!(
            view_for_host(Some("workspace-a"), Some("machine-1"), &failed, now()),
            Some(RelayRunnerView::Unavailable { .. })
        ));
    }

    #[test]
    fn disabled_inventory_host_has_no_relayrunner_workload() {
        let mut host = crate::demo_desired::inventory().hosts[0].clone();
        host.enabled = false;
        host.relayrunner_workspace = Some("workspace-a".into());
        host.relayrunner_machine_id = Some("machine-1".into());
        let observations = observations("machine-1", true, vec![job("job", "in_progress")]);

        assert_eq!(view_for_inventory_host(Some(&host), &observations, now()), None);
    }

    #[tokio::test]
    async fn http_client_scopes_requests_refuses_redirects_and_bounds_bodies() {
        async fn machines(request: Request) -> Json<serde_json::Value> {
            assert_eq!(request.headers()["x-relayrunner-workspace"], "workspace-a");
            assert_eq!(request.headers()["authorization"], "Bearer test-token");
            Json(serde_json::json!([]))
        }
        let base = crate::test_server::serve(axum::Router::new().route("/machines", get(machines))).await;
        let client = RelayRunnerClient::new(&base);
        assert_eq!(
            client.machines_request("workspace-a", "test-token").await.unwrap(),
            serde_json::json!([])
        );

        let base = crate::test_server::serve(
            axum::Router::new()
                .route("/machines", get(|| async { Redirect::temporary("/elsewhere") }))
                .route("/elsewhere", get(|| async { "must not follow" })),
        )
        .await;
        let client = RelayRunnerClient::new(&base);
        assert_eq!(
            client.machines_request("workspace-a", "test-token").await.unwrap_err(),
            RelayRunnerError::Http(307)
        );

        let oversized = "x".repeat(MAX_RESPONSE_BYTES + 1);
        let base = crate::test_server::serve(axum::Router::new().route(
            "/machines",
            get(move || {
                let oversized = oversized.clone();
                async move { oversized }
            }),
        ))
        .await;
        let client = RelayRunnerClient::new(&base);
        assert_eq!(
            client.machines_request("workspace-a", "test-token").await.unwrap_err(),
            RelayRunnerError::Decode("response exceeded 2 MiB".into())
        );
    }
}
