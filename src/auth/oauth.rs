//! Raw OAuth 2.0 requests against Google's endpoints.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use url::Url;

use super::AuthError;

pub const SCOPE_YOUTUBE_READONLY: &str = "https://www.googleapis.com/auth/youtube.readonly";
/// Read and write access to the account, needed to like songs (`videos.rate`).
pub const SCOPE_YOUTUBE: &str = "https://www.googleapis.com/auth/youtube";
pub const SCOPE_YOUTUBE_FORCE_SSL: &str = "https://www.googleapis.com/auth/youtube.force-ssl";

#[derive(Debug, Clone)]
pub struct OAuthConfig {
    pub client_id: String,
    /// Google issues a secret even for desktop clients. It is not confidential
    /// there (RFC 8252 §8.5) but the token endpoint still expects it.
    pub client_secret: Option<String>,
    pub scopes: Vec<String>,
    pub auth_url: String,
    pub token_url: String,
    /// Empty when the provider has no revocation endpoint (Spotify).
    pub revoke_url: String,
    /// Extra query parameters for the consent URL.
    pub extra_auth_params: Vec<(String, String)>,
    /// Port of the local redirect listener; 0 picks a free one. Providers
    /// that need the redirect registered in advance (Spotify) use a fixed port.
    pub redirect_port: u16,
}

impl OAuthConfig {
    /// Google endpoints with the `youtube` scope (read and write, so songs can be liked).
    pub fn google(client_id: impl Into<String>, client_secret: Option<String>) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret,
            scopes: vec![SCOPE_YOUTUBE.to_owned()],
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
            token_url: "https://oauth2.googleapis.com/token".to_owned(),
            revoke_url: "https://oauth2.googleapis.com/revoke".to_owned(),
            // Offline access plus a forced consent screen makes Google return
            // a refresh token on every sign-in.
            extra_auth_params: vec![("access_type".to_owned(), "offline".to_owned()), ("prompt".to_owned(), "consent".to_owned())],
            redirect_port: 0,
        }
    }

    /// Spotify's endpoints with the read-only library scopes. Spotify's
    /// authorization-code flow with PKCE needs only the client ID.
    pub fn spotify(client_id: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: None,
            scopes: SPOTIFY_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
            auth_url: "https://accounts.spotify.com/authorize".to_owned(),
            token_url: "https://accounts.spotify.com/api/token".to_owned(),
            revoke_url: String::new(),
            extra_auth_params: Vec::new(),
            redirect_port: SPOTIFY_REDIRECT_PORT,
        }
    }
}

/// The redirect address registered for the app in the Spotify dashboard is
/// `http://127.0.0.1:8888/callback`.
pub const SPOTIFY_REDIRECT_PORT: u16 = 8888;
const SPOTIFY_SCOPES: [&str; 3] = ["user-library-read", "playlist-read-private", "playlist-read-collaborative"];

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix seconds at which `access_token` stops working.
    pub expires_at: u64,
    pub scope: Option<String>,
}

impl TokenSet {
    /// True if the access token is expired or will be within `skew_secs`.
    pub fn needs_refresh(&self, skew_secs: u64) -> bool {
        now_unix() + skew_secs >= self.expires_at
    }
}

// Tokens must never end up in logs.
impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "<redacted>"))
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .finish()
    }
}

pub(crate) fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct ErrorResponse {
    error: String,
    error_description: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OAuthClient {
    cfg: OAuthConfig,
    http: reqwest::Client,
}

impl OAuthClient {
    pub fn new(cfg: OAuthConfig) -> Self {
        Self { cfg, http: reqwest::Client::new() }
    }

    pub fn redirect_port(&self) -> u16 {
        self.cfg.redirect_port
    }

    /// The consent-page URL.
    pub fn authorization_url(&self, redirect_uri: &str, state: &str, code_challenge: &str) -> Url {
        let mut url = Url::parse(&self.cfg.auth_url).expect("auth_url is a valid URL");
        url.query_pairs_mut()
            .append_pair("client_id", &self.cfg.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", &self.cfg.scopes.join(" "))
            .append_pair("state", state)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        for (key, value) in &self.cfg.extra_auth_params {
            url.query_pairs_mut().append_pair(key, value);
        }
        url
    }

    pub async fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
        code_verifier: &str,
    ) -> Result<TokenSet, AuthError> {
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", code_verifier),
            ("client_id", self.cfg.client_id.as_str()),
        ];
        if let Some(secret) = &self.cfg.client_secret {
            form.push(("client_secret", secret));
        }
        self.token_request(&form, None).await
    }

    /// Trades a refresh token for a new access token. Google does not repeat
    /// the refresh token in the response, so the old one is carried over.
    pub async fn refresh(&self, refresh_token: &str) -> Result<TokenSet, AuthError> {
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", self.cfg.client_id.as_str()),
        ];
        if let Some(secret) = &self.cfg.client_secret {
            form.push(("client_secret", secret));
        }
        match self.token_request(&form, Some(refresh_token)).await {
            // `invalid_grant` on refresh means revoked, expired or password changed.
            Err(AuthError::TokenEndpoint { status: 400, message }) if message.starts_with("invalid_grant") => {
                Err(AuthError::ReauthRequired)
            }
            other => other,
        }
    }

    /// Best-effort revocation of a refresh or access token.
    pub async fn revoke(&self, token: &str) -> Result<(), AuthError> {
        if self.cfg.revoke_url.is_empty() {
            return Ok(());
        }
        let response = self.http.post(&self.cfg.revoke_url).form(&[("token", token)]).send().await?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(AuthError::TokenEndpoint {
                status: response.status().as_u16(),
                message: "token revocation failed".to_owned(),
            })
        }
    }

    async fn token_request(
        &self,
        form: &[(&str, &str)],
        previous_refresh: Option<&str>,
    ) -> Result<TokenSet, AuthError> {
        let response = self.http.post(&self.cfg.token_url).form(form).send().await?;
        let status = response.status();
        let body = response.text().await?;

        if status != StatusCode::OK {
            let message = match serde_json::from_str::<ErrorResponse>(&body) {
                Ok(e) => match e.error_description {
                    Some(desc) => format!("{}: {desc}", e.error),
                    None => e.error,
                },
                Err(_) => "no error details".to_owned(),
            };
            return Err(AuthError::TokenEndpoint { status: status.as_u16(), message });
        }

        let parsed: TokenResponse =
            serde_json::from_str(&body).map_err(|e| AuthError::Malformed(e.to_string()))?;
        Ok(TokenSet {
            access_token: parsed.access_token,
            refresh_token: parsed.refresh_token.or_else(|| previous_refresh.map(str::to_owned)),
            expires_at: now_unix() + parsed.expires_in,
            scope: parsed.scope,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::MockServer;

    fn client(token_url: String) -> OAuthClient {
        let mut cfg = OAuthConfig::google("cid", Some("secret".into()));
        cfg.token_url = token_url;
        OAuthClient::new(cfg)
    }

    #[test]
    fn authorization_url_carries_pkce_and_offline_access() {
        let url = client(String::new()).authorization_url("http://127.0.0.1:9/callback", "st", "ch");
        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(pairs["client_id"], "cid");
        assert_eq!(pairs["response_type"], "code");
        assert_eq!(pairs["state"], "st");
        assert_eq!(pairs["code_challenge"], "ch");
        assert_eq!(pairs["code_challenge_method"], "S256");
        assert_eq!(pairs["access_type"], "offline");
        assert_eq!(pairs["scope"], SCOPE_YOUTUBE);
        assert_eq!(pairs["redirect_uri"], "http://127.0.0.1:9/callback");
    }

    #[test]
    fn debug_output_redacts_tokens() {
        let t = TokenSet {
            access_token: "super-secret-access".into(),
            refresh_token: Some("super-secret-refresh".into()),
            expires_at: 1,
            scope: None,
        };
        let shown = format!("{t:?}");
        assert!(!shown.contains("super-secret"));
    }

    #[tokio::test]
    async fn exchange_code_sends_pkce_verifier_and_parses_tokens() {
        let server = MockServer::start(|_| {
            (200, r#"{"access_token":"a1","expires_in":3600,"refresh_token":"r1","scope":"s"}"#.into())
        })
        .await;
        let tokens = client(format!("{}/token", server.base))
            .exchange_code("the-code", "http://127.0.0.1:1/callback", "the-verifier")
            .await
            .unwrap();

        assert_eq!(tokens.access_token, "a1");
        assert_eq!(tokens.refresh_token.as_deref(), Some("r1"));
        assert!(!tokens.needs_refresh(60));

        let req = &server.requests()[0];
        assert!(req.body.contains("grant_type=authorization_code"));
        assert!(req.body.contains("code=the-code"));
        assert!(req.body.contains("code_verifier=the-verifier"));
        assert!(req.body.contains("client_secret=secret"));
    }

    #[tokio::test]
    async fn refresh_keeps_the_existing_refresh_token() {
        let server = MockServer::start(|_| (200, r#"{"access_token":"a2","expires_in":3600}"#.into())).await;
        let tokens = client(format!("{}/token", server.base)).refresh("old-refresh").await.unwrap();
        assert_eq!(tokens.access_token, "a2");
        assert_eq!(tokens.refresh_token.as_deref(), Some("old-refresh"));
    }

    #[tokio::test]
    async fn invalid_grant_on_refresh_requires_new_sign_in() {
        let server = MockServer::start(|_| {
            (400, r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#.into())
        })
        .await;
        let err = client(format!("{}/token", server.base)).refresh("r").await.unwrap_err();
        assert!(matches!(err, AuthError::ReauthRequired), "got {err:?}");
    }

    #[tokio::test]
    async fn other_endpoint_errors_are_reported_with_details() {
        let server = MockServer::start(|_| (401, r#"{"error":"invalid_client"}"#.into())).await;
        let err = client(format!("{}/token", server.base)).exchange_code("c", "r", "v").await.unwrap_err();
        match err {
            AuthError::TokenEndpoint { status, message } => {
                assert_eq!(status, 401);
                assert_eq!(message, "invalid_client");
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
