//! Google sign-in for a desktop app.
//!
//! The flow is OAuth 2.0 for installed applications (RFC 8252): the system
//! browser opens Google's consent page, Google redirects to a one-shot
//! listener on `127.0.0.1`, and the authorization code is exchanged for
//! tokens using PKCE (RFC 7636). [`TokenManager`] then hands out access
//! tokens, refreshing them when needed.
//!
//! # Google Cloud Console setup
//! 1. Create a project and enable **YouTube Data API v3**.
//! 2. Configure the OAuth consent screen. While the app is in "Testing",
//!    add your Google account as a test user. Refresh tokens issued to
//!    testing apps expire after 7 days; publish the app to avoid that.
//! 3. Create credentials of type **OAuth client ID → Desktop app**.
//! 4. Under Data Access, add `https://www.googleapis.com/auth/youtube`. It
//!    allows liking songs; `youtube.readonly` is enough if you only read.

mod flow;
mod loopback;
mod oauth;
mod pkce;
mod store;
mod token;

pub use flow::login;
pub use oauth::{OAuthClient, OAuthConfig, SCOPE_YOUTUBE, SPOTIFY_REDIRECT_PORT, SCOPE_YOUTUBE_FORCE_SSL, SCOPE_YOUTUBE_READONLY, TokenSet};
pub use store::{FallbackStore, FileStore, MemoryStore, TokenStore, default_store, store_for};
pub use token::TokenManager;

#[cfg(feature = "keyring")]
pub use store::KeyringStore;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("not signed in")]
    NotSignedIn,
    #[error("the saved sign-in expired or was revoked; sign in again")]
    ReauthRequired,
    #[error("sign-in was cancelled")]
    Cancelled,
    #[error("timed out waiting for the browser sign-in")]
    Timeout,
    #[error("authorization was denied: {0}")]
    Denied(String),
    #[error("the sign-in server rejected the request ({status}): {message}")]
    TokenEndpoint { status: u16, message: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("credential storage error: {0}")]
    Storage(String),
    #[error("unexpected response from the sign-in server: {0}")]
    Malformed(String),
}
