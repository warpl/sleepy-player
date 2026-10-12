//! The interactive browser sign-in.

use std::time::Duration;

use tokio_util::sync::CancellationToken;
use url::Url;

use super::loopback::LoopbackServer;
use super::oauth::{OAuthClient, TokenSet};
use super::pkce::{Pkce, random_token};
use super::AuthError;

/// How long to wait for the user to finish in the browser.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Runs the full authorization-code + PKCE flow and returns the new tokens.
///
/// `on_url` receives the consent URL as soon as the local listener is ready.
/// Open it in a browser (for example with the `webbrowser` crate) and/or print
/// it so the user can open it manually on headless machines.
pub async fn login(
    oauth: &OAuthClient,
    cancel: &CancellationToken,
    on_url: impl FnOnce(&Url),
) -> Result<TokenSet, AuthError> {
    let server = LoopbackServer::bind_port(oauth.redirect_port()).await?;
    let redirect_uri = server.redirect_uri();
    let pkce = Pkce::generate();
    let state = random_token(16);

    on_url(&oauth.authorization_url(&redirect_uri, &state, &pkce.challenge));

    let code = server.wait_for_code(&state, cancel, LOGIN_TIMEOUT).await?;
    oauth.exchange_code(&code, &redirect_uri, &pkce.verifier).await
}
