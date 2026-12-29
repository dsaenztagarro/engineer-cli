//! The sweep's sign-in: the stored refresh token or nothing, never a browser and never a prompt.

use crate::api::ApiClient;
use crate::auth;
use crate::config::Config;

/// Where the refresh token is kept between runs.
pub trait RefreshTokens {
    fn load(&self) -> color_eyre::Result<Option<String>>;
    fn store(&self, token: &str) -> color_eyre::Result<()>;
}

/// The OS keyring, under the identity host, as `engineer login` left it.
pub struct Keyring<'a>(pub &'a Config);

impl RefreshTokens for Keyring<'_> {
    fn load(&self) -> color_eyre::Result<Option<String>> {
        auth::load_refresh(self.0)
    }

    fn store(&self, token: &str) -> color_eyre::Result<()> {
        auth::store_refresh(self.0, token)
    }
}

pub enum Connected {
    Api(Box<ApiClient>),
    SignInNeeded(String),
    Offline(String),
}

/// The keyring is read before anything is requested, so a machine never signed in asks no server anything.
pub async fn connect(cfg: &Config, tokens: &dyn RefreshTokens) -> Connected {
    let refresh_token = match tokens.load() {
        Ok(Some(token)) => token,
        Ok(None) => return Connected::SignInNeeded("no sign-in stored".into()),
        Err(e) => {
            return Connected::SignInNeeded(format!("the keyring could not be read: {e}"));
        }
    };
    let host = cfg
        .identity_url
        .host_str()
        .unwrap_or("identity")
        .to_string();
    let discovery = match auth::discover(cfg).await {
        Ok(discovery) => discovery,
        Err(_) => return Connected::Offline(format!("can't reach {host}")),
    };
    match auth::refresh(cfg, &discovery, &refresh_token).await {
        Ok(issued) => {
            if let Some(rotated) = &issued.refresh {
                if let Err(e) = tokens.store(rotated) {
                    tracing::warn!(error = %e, "the rotated refresh token was not stored");
                }
            }
            Connected::Api(Box::new(ApiClient::with_token(
                cfg.api_url.clone(),
                issued.access,
            )))
        }
        Err(e) if refused(&e) => {
            Connected::SignInNeeded(format!("{host} refused the stored sign-in"))
        }
        Err(_) => Connected::Offline(format!("can't reach {host}")),
    }
}

/// A 4xx from the token endpoint: the refresh token is revoked or expired.
fn refused(e: &color_eyre::Report) -> bool {
    e.chain()
        .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
        .any(|e| e.status().is_some_and(|status| status.is_client_error()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    use url::Url;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// A refresh token held in memory, never the machine's keyring.
    pub struct Held(pub Mutex<Option<String>>);

    impl RefreshTokens for Held {
        fn load(&self) -> color_eyre::Result<Option<String>> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn store(&self, token: &str) -> color_eyre::Result<()> {
            *self.0.lock().unwrap() = Some(token.into());
            Ok(())
        }
    }

    pub fn config(server: &MockServer) -> Config {
        Config {
            identity_url: Url::parse(&server.uri()).unwrap(),
            api_url: Url::parse(&server.uri()).unwrap(),
            ..Config::default()
        }
    }

    pub async fn identity(server: &MockServer, token_status: u16) {
        Mock::given(method("GET"))
            .and(path("/.well-known/oauth-authorization-server"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "authorization_endpoint": format!("{}/oauth/authorize", server.uri()),
                "token_endpoint": format!("{}/oauth/token", server.uri()),
            })))
            .mount(server)
            .await;
        let body = if token_status == 200 {
            serde_json::json!({ "access_token": "access", "refresh_token": "rotated", "expires_in": 3600 })
        } else {
            serde_json::json!({ "error": "invalid_grant" })
        };
        Mock::given(method("POST"))
            .and(path("/oauth/token"))
            .respond_with(ResponseTemplate::new(token_status).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn with_no_stored_sign_in_nothing_is_requested() {
        let server = MockServer::start().await;
        let connected = connect(&config(&server), &Held(Mutex::new(None))).await;
        assert!(matches!(connected, Connected::SignInNeeded(_)));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refused_refresh_token_is_sign_in_needed_not_offline() {
        let server = MockServer::start().await;
        identity(&server, 400).await;
        let connected = connect(&config(&server), &Held(Mutex::new(Some("old".into())))).await;
        assert!(matches!(connected, Connected::SignInNeeded(_)));
    }

    #[tokio::test]
    async fn an_unreachable_identity_host_is_offline() {
        let cfg = Config {
            identity_url: Url::parse("http://127.0.0.1:1/").unwrap(),
            ..Config::default()
        };
        let connected = connect(&cfg, &Held(Mutex::new(Some("old".into())))).await;
        assert!(matches!(connected, Connected::Offline(_)));
    }

    #[tokio::test]
    async fn a_rotated_refresh_token_is_kept() {
        let server = MockServer::start().await;
        identity(&server, 200).await;
        let tokens = Held(Mutex::new(Some("old".into())));
        assert!(matches!(
            connect(&config(&server), &tokens).await,
            Connected::Api(_)
        ));
        assert_eq!(tokens.0.lock().unwrap().as_deref(), Some("rotated"));
    }
}
