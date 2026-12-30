//! The sweep's sign-in: the stored refresh token or nothing, never a browser, and never a wait on a keychain dialog when no one is there.

use std::sync::Arc;
use std::time::Duration;

use crate::api::ApiClient;
use crate::auth;
use crate::config::Config;

/// How long an unattended sweep waits on the keyring before taking its silence for a dialog no one will answer.
pub const KEYCHAIN_PATIENCE: Duration = Duration::from_secs(5);

/// Where the refresh token is kept between runs.
pub trait RefreshTokens: Send + Sync {
    fn load(&self) -> color_eyre::Result<Option<String>>;
    fn store(&self, token: &str) -> color_eyre::Result<()>;
}

/// The OS keyring, under the identity host, as `engineer login` left it. Unattended, the keychain may not show a dialog.
pub struct Keyring {
    pub cfg: Config,
    pub attended: bool,
}

impl RefreshTokens for Keyring {
    fn load(&self) -> color_eyre::Result<Option<String>> {
        if self.attended {
            auth::load_refresh(&self.cfg)
        } else {
            auth::load_refresh_unattended(&self.cfg)
        }
    }

    fn store(&self, token: &str) -> color_eyre::Result<()> {
        if self.attended {
            auth::store_refresh(&self.cfg, token)
        } else {
            auth::store_refresh_unattended(&self.cfg, token)
        }
    }
}

pub enum Connected {
    Api(Box<ApiClient>),
    SignInNeeded(String),
    /// The keychain wants a person to allow this binary, and none is there to.
    KeychainAsked(String),
    Offline(String),
}

const KEYCHAIN_ASKED: &str = "this build of engineer may not read its sign-in without asking";

enum Unread {
    Asked,
    Failed(String),
}

/// The read on its own thread, so a keychain that never answers cannot hold the sweep, or its lock, past `patience`.
async fn read(
    tokens: Arc<dyn RefreshTokens>,
    patience: Option<Duration>,
) -> Result<Option<String>, Unread> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(tokens.load());
    });
    let answered = match patience {
        Some(patience) => match tokio::time::timeout(patience, rx).await {
            Ok(answered) => answered,
            Err(_) => return Err(Unread::Asked),
        },
        None => rx.await,
    };
    match answered {
        Ok(Ok(token)) => Ok(token),
        Ok(Err(e)) if e.downcast_ref::<auth::PermissionAsked>().is_some() => Err(Unread::Asked),
        Ok(Err(e)) => Err(Unread::Failed(e.to_string())),
        Err(_) => Err(Unread::Failed(
            "the keyring read ended without an answer".into(),
        )),
    }
}

/// The keyring is read before anything is requested, so a machine never signed in asks no server anything.
/// `patience` bounds the read; none is for a person at the terminal, who may be answering a dialog.
pub async fn connect(
    cfg: &Config,
    tokens: Arc<dyn RefreshTokens>,
    patience: Option<Duration>,
) -> Connected {
    let refresh_token = match read(tokens.clone(), patience).await {
        Ok(Some(token)) => token,
        Ok(None) => return Connected::SignInNeeded("no sign-in stored".into()),
        Err(Unread::Asked) => return Connected::KeychainAsked(KEYCHAIN_ASKED.into()),
        Err(Unread::Failed(e)) => {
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

    pub fn held(token: Option<&str>) -> Arc<dyn RefreshTokens> {
        Arc::new(Held(Mutex::new(token.map(str::to_string))))
    }

    /// A keychain showing a dialog no one answers.
    pub struct Waiting;

    impl RefreshTokens for Waiting {
        fn load(&self) -> color_eyre::Result<Option<String>> {
            std::thread::sleep(Duration::from_secs(3600));
            Ok(Some("never".into()))
        }
        fn store(&self, _: &str) -> color_eyre::Result<()> {
            Ok(())
        }
    }

    /// A keychain forbidden a dialog, refusing in its place.
    struct Refusing;

    impl RefreshTokens for Refusing {
        fn load(&self) -> color_eyre::Result<Option<String>> {
            Err(auth::PermissionAsked.into())
        }
        fn store(&self, _: &str) -> color_eyre::Result<()> {
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_keychain_that_does_not_answer_in_time_is_a_permission_asked_for_and_nothing_is_requested(
    ) {
        let server = MockServer::start().await;
        let connected = connect(&config(&server), Arc::new(Waiting), Some(KEYCHAIN_PATIENCE)).await;
        assert!(matches!(connected, Connected::KeychainAsked(_)));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_keychain_refusing_a_dialog_is_a_permission_asked_for_not_a_sign_in_needed() {
        let server = MockServer::start().await;
        let connected = connect(
            &config(&server),
            Arc::new(Refusing),
            Some(KEYCHAIN_PATIENCE),
        )
        .await;
        assert!(matches!(connected, Connected::KeychainAsked(_)));
    }

    #[tokio::test]
    async fn with_no_stored_sign_in_nothing_is_requested() {
        let server = MockServer::start().await;
        let connected = connect(&config(&server), held(None), Some(KEYCHAIN_PATIENCE)).await;
        assert!(matches!(connected, Connected::SignInNeeded(_)));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refused_refresh_token_is_sign_in_needed_not_offline() {
        let server = MockServer::start().await;
        identity(&server, 400).await;
        let connected = connect(&config(&server), held(Some("old")), None).await;
        assert!(matches!(connected, Connected::SignInNeeded(_)));
    }

    #[tokio::test]
    async fn an_unreachable_identity_host_is_offline() {
        let cfg = Config {
            identity_url: Url::parse("http://127.0.0.1:1/").unwrap(),
            ..Config::default()
        };
        let connected = connect(&cfg, held(Some("old")), None).await;
        assert!(matches!(connected, Connected::Offline(_)));
    }

    #[tokio::test]
    async fn a_rotated_refresh_token_is_kept() {
        let server = MockServer::start().await;
        identity(&server, 200).await;
        let tokens = Arc::new(Held(Mutex::new(Some("old".into()))));
        assert!(matches!(
            connect(&config(&server), tokens.clone(), None).await,
            Connected::Api(_)
        ));
        assert_eq!(tokens.0.lock().unwrap().as_deref(), Some("rotated"));
    }
}
