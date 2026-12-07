//! Read-only RelayRunner authorisation for the desktop app.
mod login;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use fleet::engine::SecretStore;
use fleet::relayrunner::RelayRunnerTokenSource;
use futures::future::BoxFuture;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::poller::Poller;

const ACCOUNT: &str = "relayrunner:oauth-grant";
const AUTH: &str = "https://app.relayrunner.dev/api/auth/oauth2";
// RelayRunner publishes this audience in its OAuth protected resource metadata.
const RESOURCE: &str = "https://agents.relayrunner.app/mcp";

// Tokens and PKCE parameters stay in the native process.
#[derive(Clone)]
pub(crate) struct RelayRunnerAuth {
    client: Client,
    secrets: Arc<dyn SecretStore>,
    refresh: Arc<Mutex<()>>,
    signing_in: Arc<Mutex<()>>,
}

#[derive(Serialize, Deserialize)]
struct Grant {
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at: i64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    token_type: String,
    expires_in: i64,
    scope: Option<String>,
}

impl TokenResponse {
    fn grant(self, client_id: String, previous_refresh: Option<String>, now: i64) -> Result<Grant, String> {
        if !self.token_type.eq_ignore_ascii_case("bearer")
            || self.access_token.is_empty()
            || self.expires_in <= 0
            || self
                .scope
                .is_some_and(|s| !s.split_whitespace().any(|part| part == "workspace:read"))
        {
            return Err("RelayRunner did not grant read access. Reconnect in Settings.".into());
        }
        let refresh_token = self
            .refresh_token
            .filter(|s| !s.is_empty())
            .or(previous_refresh)
            .ok_or("RelayRunner did not grant offline access. Reconnect in Settings.")?;
        Ok(Grant {
            client_id,
            access_token: self.access_token,
            refresh_token,
            expires_at: now
                .checked_add(self.expires_in)
                .ok_or("RelayRunner returned an invalid token expiry.")?,
        })
    }
}

impl RelayRunnerAuth {
    pub(crate) fn new(secrets: Arc<dyn SecretStore>) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            secrets,
            refresh: Arc::new(Mutex::new(())),
            signing_in: Arc::new(Mutex::new(())),
        })
    }

    async fn read(&self) -> Result<Option<Grant>, String> {
        let secrets = self.secrets.clone();
        let value = tokio::task::spawn_blocking(move || secrets.get(ACCOUNT))
            .await
            .map_err(|_| "Could not read the RelayRunner Keychain item.")??;
        value
            .map(|s| {
                serde_json::from_str(&s)
                    .map_err(|_| "Reconnect RelayRunner to replace its unreadable Keychain item.".into())
            })
            .transpose()
    }

    async fn write(&self, grant: &Grant) -> Result<(), String> {
        let value = serde_json::to_string(grant).map_err(|_| "Could not encode the RelayRunner credentials.")?;
        let secrets = self.secrets.clone();
        tokio::task::spawn_blocking(move || secrets.set(ACCOUNT, &value))
            .await
            .map_err(|_| "Could not save the RelayRunner Keychain item.")?
    }

    async fn exchange(&self, fields: &[(&str, &str)]) -> Result<TokenResponse, String> {
        let mut fields = fields.to_vec();
        fields.push(("resource", RESOURCE));
        let response = self
            .client
            .post(format!("{AUTH}/token"))
            .form(&fields)
            .send()
            .await
            .map_err(|_| "Could not reach RelayRunner to authorise Fleet.")?;
        if !response.status().is_success() {
            return Err(format!(
                "RelayRunner declined the token request (HTTP {}). Reconnect in Settings.",
                response.status().as_u16()
            ));
        }
        response
            .json()
            .await
            .map_err(|_| "RelayRunner returned an unreadable token response.".into())
    }
}

impl RelayRunnerTokenSource for RelayRunnerAuth {
    fn access_token(&self, workspace: String) -> BoxFuture<'static, Result<Option<String>, String>> {
        let auth = self.clone();
        Box::pin(async move {
            if std::env::var("FLEET_RELAYRUNNER_WORKSPACE").as_deref() == Ok(workspace.as_str())
                && let Ok(token) = std::env::var("FLEET_RELAYRUNNER_ACCESS_TOKEN")
                && !token.is_empty()
            {
                return Ok(Some(token));
            }
            // A rotated refresh token is single-use across all selected workspaces.
            let _guard = auth.refresh.lock().await;
            let Some(grant) = auth.read().await? else {
                return Ok(None);
            };
            let now = Utc::now().timestamp();
            if grant.expires_at > now + 60 {
                return Ok(Some(grant.access_token));
            }
            let response = auth
                .exchange(&[
                    ("grant_type", "refresh_token"),
                    ("client_id", &grant.client_id),
                    ("refresh_token", &grant.refresh_token),
                ])
                .await?;
            let renewed = response.grant(grant.client_id, Some(grant.refresh_token), now)?;
            auth.write(&renewed).await?;
            Ok(Some(renewed.access_token))
        })
    }
}

#[tauri::command]
pub(crate) async fn relayrunner_connected(auth: tauri::State<'_, Arc<RelayRunnerAuth>>) -> Result<bool, String> {
    Ok(auth.read().await?.is_some())
}

#[tauri::command]
pub(crate) async fn connect_relayrunner(
    auth: tauri::State<'_, Arc<RelayRunnerAuth>>,
    poller: tauri::State<'_, Poller>,
) -> Result<(), String> {
    let _login = auth
        .signing_in
        .try_lock()
        .map_err(|_| "A RelayRunner sign-in is already open.")?;
    let grant = login::sign_in(&auth).await?;
    let _refresh = auth.refresh.lock().await;
    auth.write(&grant).await?;
    poller.refresh_now();
    Ok(())
}

#[tauri::command]
pub(crate) async fn disconnect_relayrunner(
    auth: tauri::State<'_, Arc<RelayRunnerAuth>>,
    poller: tauri::State<'_, Poller>,
) -> Result<(), String> {
    let _login = auth
        .signing_in
        .try_lock()
        .map_err(|_| "Finish the open RelayRunner sign-in first.")?;
    let _refresh = auth.refresh.lock().await;
    let secrets = auth.secrets.clone();
    tokio::task::spawn_blocking(move || secrets.delete(ACCOUNT))
        .await
        .map_err(|_| "Could not remove the RelayRunner Keychain item.")??;
    poller.refresh_now();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> TokenResponse {
        TokenResponse {
            access_token: "example".into(),
            refresh_token: None,
            token_type: "Bearer".into(),
            expires_in: 900,
            scope: Some("workspace:read offline_access".into()),
        }
    }

    #[test]
    fn optional_refresh_rotation_keeps_or_replaces_the_previous_token() {
        let grant = token().grant("client".into(), Some("first".into()), 100).unwrap();
        assert_eq!((grant.expires_at, grant.refresh_token.as_str()), (1000, "first"));
        let replaced = TokenResponse {
            refresh_token: Some("second".into()),
            ..token()
        }
        .grant(grant.client_id, Some(grant.refresh_token), 200)
        .unwrap();
        assert_eq!((replaced.expires_at, replaced.refresh_token.as_str()), (1100, "second"));
    }

    #[test]
    fn initial_connection_requires_offline_and_workspace_read_access() {
        assert!(token().grant("client".into(), None, 100).is_err());
        let denied = TokenResponse {
            scope: Some("profile".into()),
            ..token()
        };
        assert!(denied.grant("client".into(), Some("refresh".into()), 100).is_err());
    }
}
