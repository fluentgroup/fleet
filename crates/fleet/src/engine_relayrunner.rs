//! RelayRunner collection through the engine's normal refresh lifecycle.

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::Utc;
use futures::{StreamExt, stream};

use super::Engine;
use crate::model::{RelayRunnerObservation, Timed};
use crate::relayrunner::{RelayRunnerSource, RelayRunnerTokenSource};
use crate::sync::RwLockExt;

impl Engine {
    /// Replaces RelayRunner credential loading, including OAuth refresh, before the engine is shared.
    pub fn with_relayrunner_token_source(mut self, source: Arc<dyn RelayRunnerTokenSource>) -> Self {
        self.relayrunner_tokens = source;
        self
    }

    /// Replaces RelayRunner HTTP collection with a deterministic boundary in tests.
    pub fn with_relayrunner_source(mut self, source: Arc<dyn RelayRunnerSource>) -> Self {
        self.relayrunner_source = source;
        self
    }

    /// Lists configured RelayRunner workspaces with at most four concurrent requests.
    /// Concurrent refresh requests coalesce, and failures clear unconfirmed active jobs.
    pub async fn poll_relayrunner(&self) {
        let Ok(_poll) = self.relayrunner_poll.try_lock() else {
            return;
        };
        if self.config().demo_mode {
            return;
        }
        let Ok(inventory) = self.read_inventory().await else {
            return;
        };
        let workspaces = inventory
            .hosts
            .iter()
            .filter(|host| host.enabled)
            .filter_map(|host| host.relayrunner_workspace.clone())
            .collect::<BTreeSet<_>>();
        self.state
            .obs
            .write_locked()
            .relayrunner
            .retain(|workspace, _| workspaces.contains(workspace));

        let tokens = &self.relayrunner_tokens;
        let source = &self.relayrunner_source;
        let mut reads = stream::iter(workspaces.into_iter().map(|workspace| {
            let tokens = tokens.clone();
            let source = source.clone();
            async move {
                let result = match tokens.access_token(workspace.clone()).await {
                    Ok(Some(token)) => source
                        .machines(workspace.clone(), token)
                        .await
                        .map_err(|error| error.to_string()),
                    Ok(None) => Err("RelayRunner is not connected for this workspace.".into()),
                    Err(error) => Err(error),
                };
                (workspace, result)
            }
        }))
        .buffer_unordered(4);

        while let Some((workspace, result)) = reads.next().await {
            let now = Utc::now();
            let observation = match result {
                Ok(machines) => RelayRunnerObservation {
                    machines: Some(Timed::new(now, machines)),
                    error: None,
                },
                Err(error) => RelayRunnerObservation {
                    machines: None,
                    error: Some(Timed::new(now, error)),
                },
            };
            self.state.obs.write_locked().relayrunner.insert(workspace, observation);
            self.view_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use futures::future::BoxFuture;

    use super::*;
    use crate::engine::MemorySecrets;
    use crate::model::{RelayRunnerJob, RelayRunnerMachine};
    use crate::relayrunner::RelayRunnerError;
    use crate::sync::MutexExt;

    struct Token;

    impl RelayRunnerTokenSource for Token {
        fn access_token(&self, _workspace: String) -> BoxFuture<'static, Result<Option<String>, String>> {
            Box::pin(async { Ok(Some("test-token".into())) })
        }
    }

    struct Source(Mutex<VecDeque<Result<Vec<RelayRunnerMachine>, RelayRunnerError>>>);

    impl RelayRunnerSource for Source {
        fn machines(
            &self,
            _workspace: String,
            _access_token: String,
        ) -> BoxFuture<'static, Result<Vec<RelayRunnerMachine>, RelayRunnerError>> {
            let response = self.0.locked().pop_front().expect("a response is queued");
            Box::pin(async move { response })
        }
    }

    #[tokio::test]
    async fn failed_poll_clears_previously_confirmed_jobs() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let inventory = directory.path().join("fleet.toml");
        std::fs::write(
            &inventory,
            r#"
[organization]
name = "acme"
url = "https://github.com/acme"
runner_group = "trusted"

[[hosts]]
id = "builder"
platform = "darwin-arm64"
ssh = "builder"
root = "~/gh-runners/acme"
service_mode = "launchagent"
labels = ["fleet", "macos-build"]
relayrunner_machine_id = "machine-1"
relayrunner_workspace = "workspace-a"
runners = [{ name = "builder-01", directory = "runner-01" }]
"#,
        )
        .expect("inventory is written");
        let source = Source(Mutex::new(VecDeque::from([
            Ok(vec![RelayRunnerMachine {
                id: "machine-1".into(),
                online: true,
                running: 1,
                jobs: vec![RelayRunnerJob {
                    id: "job-1".into(),
                    repository: Some("example/repository".into()),
                    workflow: Some("CI".into()),
                    name: Some("job".into()),
                    status: "in_progress".into(),
                    started_at: None,
                    url: Some("https://example.invalid/job/1".into()),
                }],
            }]),
            Err(RelayRunnerError::Network("offline".into())),
        ])));
        let engine = Engine::load(directory.path().join("config.json"), Arc::new(MemorySecrets::default()))
            .expect("engine loads")
            .with_relayrunner_token_source(Arc::new(Token))
            .with_relayrunner_source(Arc::new(source));
        engine
            .set_inventory_path(Some(inventory.display().to_string()))
            .expect("inventory path saves");

        engine.poll_relayrunner().await;
        assert!(
            engine.state.obs.read_locked().relayrunner["workspace-a"]
                .machines
                .is_some()
        );

        engine.poll_relayrunner().await;
        let observations = engine.state.obs.read_locked();
        let workspace = &observations.relayrunner["workspace-a"];
        assert!(workspace.machines.is_none());
        assert_eq!(
            workspace.error.as_ref().map(|error| error.value.as_str()),
            Some("RelayRunner network error: offline")
        );
    }
}
