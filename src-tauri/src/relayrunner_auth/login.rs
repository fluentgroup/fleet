//! Native OAuth PKCE sign-in using a one-time loopback callback.
use std::future::IntoFuture;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::Query;
use axum::http::{StatusCode, header};
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use fleet::sync::MutexExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use super::{AUTH, Grant, RESOURCE, RelayRunnerAuth};

const SCOPE: &str = "workspace:read offline_access";
const ISSUER: &str = "https://app.relayrunner.dev/api/auth";

#[derive(Deserialize)]
struct Registration {
    client_id: String,
}

#[derive(Deserialize)]
struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

impl Callback {
    fn for_request(&self, state: &str) -> bool {
        self.state.as_deref() == Some(state) && self.iss.as_deref().is_none_or(|iss| iss == ISSUER)
    }
}

fn random_parameter() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| "Could not generate a private RelayRunner sign-in challenge.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) async fn sign_in(auth: &RelayRunnerAuth) -> Result<Grant, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| "Could not open a local port for RelayRunner sign-in.")?;
    let address = listener
        .local_addr()
        .map_err(|_| "Could not get the RelayRunner sign-in callback address.")?;
    let redirect = format!("http://{address}/callback");
    let registration = auth
        .client
        .post(format!("{AUTH}/register"))
        .json(&serde_json::json!({
            "application_type":"native", "client_name":"Fleet workload monitor", "token_endpoint_auth_method":"none",
            "redirect_uris":[redirect], "grant_types":["authorization_code","refresh_token"],
            "response_types":["code"], "scope":SCOPE
        }))
        .send()
        .await
        .map_err(|_| "Could not reach RelayRunner to register the desktop app.")?;
    if !registration.status().is_success() {
        return Err(format!(
            "RelayRunner declined desktop registration (HTTP {}).",
            registration.status().as_u16()
        ));
    }
    let client: Registration = registration
        .json()
        .await
        .map_err(|_| "RelayRunner returned an invalid client registration.")?;
    let verifier = random_parameter()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_parameter()?;
    let mut url = reqwest::Url::parse(&format!("{AUTH}/authorize")).map_err(|_| "Invalid RelayRunner sign-in URL.")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", client.client_id.as_str()),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        ("scope", SCOPE),
        ("resource", RESOURCE),
        ("state", &state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    let (send, receive) = oneshot::channel::<Result<String, String>>();
    let send = Arc::new(Mutex::new(Some(send)));
    let app = Router::new().route(
        "/callback",
        get(move |Query(reply): Query<Callback>| {
            let valid = reply.for_request(&state);
            if valid && let Some(send) = send.locked().take() {
                let result = reply
                    .code
                    .filter(|value| !value.is_empty() && reply.error.is_none())
                    .ok_or_else(|| "RelayRunner sign-in was cancelled. You can reconnect in Settings.".to_string());
                let _received = send.send(result);
            }
            async move {
                let (status, msg) = if valid {
                    (
                        StatusCode::OK,
                        "Return to Fleet to see your RelayRunner connection. You can close this tab.",
                    )
                } else {
                    (
                        StatusCode::BAD_REQUEST,
                        "This callback does not belong to the active Fleet sign-in.",
                    )
                };
                (status, [(header::CACHE_CONTROL, "no-store")], msg)
            }
        }),
    );
    let (finish, finished) = oneshot::channel();
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _closed = finished.await;
        })
        .into_future();
    tokio::pin!(server);
    tauri_plugin_opener::open_url(url.as_str(), None::<&str>)
        .map_err(|_| "Could not open the RelayRunner sign-in page.")?;
    let code = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(600), receive) =>
            result.map_err(|_| "RelayRunner sign-in expired. Start it again in Settings.")?
                .map_err(|_| "The RelayRunner sign-in was interrupted.")?,
        _ = &mut server => return Err("The RelayRunner sign-in callback stopped.".into()),
    };
    let _closed = finish.send(());
    let _flushed = tokio::time::timeout(Duration::from_secs(2), server).await;
    let code = code?;
    let tokens = auth
        .exchange(&[
            ("grant_type", "authorization_code"),
            ("client_id", &client.client_id),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
        ])
        .await?;
    tokens.grant(client.client_id, None, Utc::now().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_must_belong_to_this_request_and_issuer() {
        let reply = Callback {
            state: Some("expected".into()),
            code: Some("code".into()),
            error: None,
            iss: Some(ISSUER.into()),
        };
        assert!(reply.for_request("expected"));
        assert!(!reply.for_request("another"));
        assert!(
            !Callback {
                iss: Some("https://example.invalid".into()),
                ..reply
            }
            .for_request("expected")
        );
    }
}
