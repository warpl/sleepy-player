//! Token lifecycle: lazy load, expiry-aware refresh, persistence, sign-out.

use std::sync::Arc;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::oauth::{OAuthClient, TokenSet};
use super::store::TokenStore;
use super::{AuthError, flow};

/// Refresh this many seconds before the access token actually expires, so a
/// request that is already in flight never carries a dead token.
const EXPIRY_SKEW_SECS: u64 = 60;

enum State {
    /// Nothing read from the store yet.
    Unloaded,
    SignedOut,
    Active(TokenSet),
}

/// Hands out valid access tokens. All refreshes go through one lock, so any
/// number of concurrent callers cause at most one refresh request.
pub struct TokenManager {
    oauth: OAuthClient,
    store: Arc<dyn TokenStore>,
    state: Mutex<State>,
}

impl TokenManager {
    pub fn new(oauth: OAuthClient, store: Arc<dyn TokenStore>) -> Self {
        Self { oauth, store, state: Mutex::new(State::Unloaded) }
    }

    pub async fn is_signed_in(&self) -> bool {
        let mut state = self.state.lock().await;
        self.ensure_loaded(&mut state).await;
        matches!(*state, State::Active(_))
    }

    /// True if the saved sign-in may change ratings (like songs): it was
    /// granted the `youtube` or `youtube.force-ssl` scope. Tokens issued
    /// before that scope was requested only have read access.
    pub async fn can_rate(&self) -> bool {
        let mut state = self.state.lock().await;
        self.ensure_loaded(&mut state).await;
        let State::Active(tokens) = &*state else {
            return false;
        };
        tokens.scope.as_deref().is_some_and(|scopes| {
            scopes
                .split_whitespace()
                .any(|s| s == super::SCOPE_YOUTUBE || s == super::SCOPE_YOUTUBE_FORCE_SSL)
        })
    }

    /// Runs the browser sign-in and persists the result. See [`flow::login`].
    pub async fn sign_in(
        &self,
        cancel: &CancellationToken,
        on_url: impl FnOnce(&Url),
    ) -> Result<(), AuthError> {
        let tokens = flow::login(&self.oauth, cancel, on_url).await?;
        let mut state = self.state.lock().await;
        self.persist(&tokens).await?;
        *state = State::Active(tokens);
        Ok(())
    }

    /// A currently valid access token, refreshing first if necessary.
    pub async fn access_token(&self) -> Result<String, AuthError> {
        let mut state = self.state.lock().await;
        self.ensure_loaded(&mut state).await;

        match &*state {
            State::Active(tokens) if !tokens.needs_refresh(EXPIRY_SKEW_SECS) => Ok(tokens.access_token.clone()),
            State::Active(_) => self.refresh_locked(&mut state).await,
            _ => Err(AuthError::NotSignedIn),
        }
    }

    /// Call after the API answered 401 for `rejected`. If another task has
    /// already replaced that token, its fresh one is returned without a
    /// second refresh request.
    pub async fn refresh_after_rejection(&self, rejected: &str) -> Result<String, AuthError> {
        let mut state = self.state.lock().await;
        self.ensure_loaded(&mut state).await;

        match &*state {
            State::Active(tokens) if tokens.access_token != rejected => Ok(tokens.access_token.clone()),
            State::Active(_) => self.refresh_locked(&mut state).await,
            _ => Err(AuthError::NotSignedIn),
        }
    }

    /// Revokes the grant at Google (best effort) and forgets it locally.
    pub async fn sign_out(&self) -> Result<(), AuthError> {
        let mut state = self.state.lock().await;
        self.ensure_loaded(&mut state).await;

        if let State::Active(tokens) = &*state {
            let token = tokens.refresh_token.as_deref().unwrap_or(&tokens.access_token);
            // Local sign-out must succeed even when offline.
            let _ = self.oauth.revoke(token).await;
        }
        *state = State::SignedOut;
        self.clear_store().await
    }

    async fn ensure_loaded(&self, state: &mut State) {
        if !matches!(state, State::Unloaded) {
            return;
        }
        let store = Arc::clone(&self.store);
        let loaded = tokio::task::spawn_blocking(move || store.load()).await;
        // An unreadable store is treated like "signed out": the user can
        // sign in again, which overwrites it.
        *state = match loaded {
            Ok(Ok(Some(tokens))) => State::Active(tokens),
            _ => State::SignedOut,
        };
    }

    async fn refresh_locked(&self, state: &mut State) -> Result<String, AuthError> {
        let State::Active(current) = &*state else {
            return Err(AuthError::NotSignedIn);
        };
        let Some(refresh_token) = current.refresh_token.clone() else {
            *state = State::SignedOut;
            let _ = self.clear_store().await;
            return Err(AuthError::ReauthRequired);
        };

        match self.oauth.refresh(&refresh_token).await {
            Ok(fresh) => {
                let access = fresh.access_token.clone();
                // Keep the new token usable even if persisting fails.
                let saved = self.persist(&fresh).await;
                *state = State::Active(fresh);
                saved.map(|()| access)
            }
            Err(AuthError::ReauthRequired) => {
                *state = State::SignedOut;
                let _ = self.clear_store().await;
                Err(AuthError::ReauthRequired)
            }
            // Network or server trouble: keep the tokens, let the caller retry.
            Err(e) => Err(e),
        }
    }

    async fn persist(&self, tokens: &TokenSet) -> Result<(), AuthError> {
        let store = Arc::clone(&self.store);
        let tokens = tokens.clone();
        tokio::task::spawn_blocking(move || store.save(&tokens))
            .await
            .map_err(|e| AuthError::Storage(e.to_string()))?
    }

    async fn clear_store(&self) -> Result<(), AuthError> {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || store.clear())
            .await
            .map_err(|e| AuthError::Storage(e.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::oauth::{OAuthConfig, now_unix};
    use crate::auth::store::MemoryStore;
    use crate::testutil::MockServer;

    fn manager(server: &MockServer, store: Arc<MemoryStore>) -> TokenManager {
        let mut cfg = OAuthConfig::google("cid", None);
        cfg.token_url = format!("{}/token", server.base);
        cfg.revoke_url = format!("{}/revoke", server.base);
        TokenManager::new(OAuthClient::new(cfg), store)
    }

    fn tokens(access: &str, expires_at: u64) -> TokenSet {
        TokenSet {
            access_token: access.into(),
            refresh_token: Some("refresh-1".into()),
            expires_at,
            scope: None,
        }
    }

    fn token_server() -> impl Fn(&crate::testutil::Recorded) -> (u16, String) + Send + Sync + 'static {
        |_| (200, r#"{"access_token":"fresh","expires_in":3600}"#.to_owned())
    }

    #[tokio::test]
    async fn rating_needs_a_write_scope() {
        let server = MockServer::start(token_server()).await;
        let with_scope = |scope: Option<&str>| {
            let store = Arc::new(MemoryStore::default());
            let mut t = tokens("a", now_unix() + 3600);
            t.scope = scope.map(str::to_owned);
            store.save(&t).unwrap();
            manager(&server, store)
        };
        assert!(with_scope(Some("https://www.googleapis.com/auth/youtube")).can_rate().await);
        assert!(with_scope(Some("openid https://www.googleapis.com/auth/youtube.force-ssl")).can_rate().await);
        assert!(!with_scope(Some("https://www.googleapis.com/auth/youtube.readonly")).can_rate().await);
        assert!(!with_scope(None).can_rate().await);
        assert!(!manager(&server, Arc::new(MemoryStore::default())).can_rate().await);
    }

    #[tokio::test]
    async fn not_signed_in_without_stored_tokens() {
        let server = MockServer::start(token_server()).await;
        let m = manager(&server, Arc::new(MemoryStore::default()));
        assert!(!m.is_signed_in().await);
        assert!(matches!(m.access_token().await, Err(AuthError::NotSignedIn)));
    }

    #[tokio::test]
    async fn valid_token_is_returned_without_network() {
        let server = MockServer::start(token_server()).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("still-good", now_unix() + 3600)).unwrap();

        let m = manager(&server, store);
        assert_eq!(m.access_token().await.unwrap(), "still-good");
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn expired_token_is_refreshed_and_persisted() {
        let server = MockServer::start(token_server()).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("stale", 0)).unwrap();

        let m = manager(&server, store.clone());
        assert_eq!(m.access_token().await.unwrap(), "fresh");

        let saved = store.load().unwrap().unwrap();
        assert_eq!(saved.access_token, "fresh");
        assert_eq!(saved.refresh_token.as_deref(), Some("refresh-1"));
    }

    #[tokio::test]
    async fn token_inside_the_skew_window_is_refreshed_early() {
        let server = MockServer::start(token_server()).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("almost-dead", now_unix() + 10)).unwrap();
        assert_eq!(manager(&server, store).access_token().await.unwrap(), "fresh");
    }

    #[tokio::test]
    async fn concurrent_callers_trigger_a_single_refresh() {
        let server = MockServer::start(token_server()).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("stale", 0)).unwrap();
        let m = Arc::new(manager(&server, store));

        let handles: Vec<_> = (0..8)
            .map(|_| {
                let m = Arc::clone(&m);
                tokio::spawn(async move { m.access_token().await.unwrap() })
            })
            .collect();
        for h in handles {
            assert_eq!(h.await.unwrap(), "fresh");
        }
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn revoked_grant_signs_the_user_out() {
        let server = MockServer::start(|_| (400, r#"{"error":"invalid_grant"}"#.into())).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("stale", 0)).unwrap();

        let m = manager(&server, store.clone());
        assert!(matches!(m.access_token().await, Err(AuthError::ReauthRequired)));
        assert_eq!(store.load().unwrap(), None);
        assert!(!m.is_signed_in().await);
    }

    #[tokio::test]
    async fn transient_failures_keep_the_saved_tokens() {
        let server = MockServer::start(|_| (503, "unavailable".into())).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("stale", 0)).unwrap();

        let m = manager(&server, store.clone());
        assert!(matches!(m.access_token().await, Err(AuthError::TokenEndpoint { status: 503, .. })));
        assert!(store.load().unwrap().is_some());
    }

    #[tokio::test]
    async fn rejection_refresh_skips_work_another_task_already_did() {
        let server = MockServer::start(token_server()).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("current", now_unix() + 3600)).unwrap();
        let m = manager(&server, store);

        // The API rejected an older token; the current one differs, so reuse it.
        assert_eq!(m.refresh_after_rejection("older").await.unwrap(), "current");
        assert!(server.requests().is_empty());

        // The API rejected the current token itself: really refresh.
        assert_eq!(m.refresh_after_rejection("current").await.unwrap(), "fresh");
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn sign_out_revokes_and_clears_even_when_revocation_fails() {
        let server = MockServer::start(|_| (500, "boom".into())).await;
        let store = Arc::new(MemoryStore::default());
        store.save(&tokens("a", now_unix() + 3600)).unwrap();

        let m = manager(&server, store.clone());
        m.sign_out().await.unwrap();
        assert_eq!(store.load().unwrap(), None);
        assert!(!m.is_signed_in().await);
        assert!(server.requests()[0].body.contains("token=refresh-1"));
    }
}
