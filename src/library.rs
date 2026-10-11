//! GUI-free controller for the signed-in user's library.
//!
//! A UI owns a [`Library`], draws from its getters, calls its action methods
//! and calls [`Library::poll`] once per frame. All slow work (OAuth, network,
//! SQLite) runs on the Tokio runtime handed to [`Library::new`]; results come
//! back through a channel, and the `repaint` callback wakes the UI.
//!
//! Policy implemented here:
//! - The cached library is shown immediately, signed in or not.
//! - On startup, a signed-in user's library is re-synced only if the last
//!   sync is older than [`STALE_AFTER_SECS`], to spare the daily API quota.
//! - Signing out revokes the grant and wipes the cached library.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::api::{ApiError, YtMusicClient};
use crate::auth::{AuthError, OAuthClient, OAuthConfig, TokenManager, default_store};
use crate::cache::{Cache, CacheError, CacheHandle, RESOURCE_PLAYLISTS, SyncError, SyncReport, sync_library};
use crate::config::GoogleConfig;
use crate::models::{Channel, Playlist, Track};

/// A sync at startup is skipped if the previous one is newer than this.
pub const STALE_AFTER_SECS: u64 = 30 * 60;
const SEARCH_LIMIT: usize = 200;

/// Everything needed to talk to Google as the user.
#[derive(Clone)]
pub struct Auth {
    pub tokens: Arc<TokenManager>,
    pub client: YtMusicClient,
}

impl Auth {
    pub fn new(tokens: Arc<TokenManager>) -> Self {
        let client = YtMusicClient::new(Arc::clone(&tokens));
        Self { tokens, client }
    }

    /// Google endpoints with the default credential store (OS keyring, file fallback).
    pub fn from_config(config: &GoogleConfig) -> Self {
        let oauth = OAuthClient::new(OAuthConfig::google(config.client_id.clone(), config.client_secret.clone()));
        Self::new(Arc::new(TokenManager::new(oauth, default_store())))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthState {
    /// No OAuth client ID is configured yet.
    Unconfigured,
    /// Looking for a saved sign-in.
    Checking,
    SignedOut,
    /// Waiting for the user to finish in the browser.
    SigningIn,
    SignedIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncState {
    Idle,
    Syncing,
}

/// What the main list currently shows, for highlighting the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    None,
    Liked,
    Playlist(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub playlists: Vec<Playlist>,
    pub subscriptions: Vec<Channel>,
    pub liked_count: usize,
    /// Unix seconds of the last successful playlist sync.
    pub last_synced: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LibraryEvent {
    /// The user opened a list; show these tracks.
    ShowTracks { title: String, tracks: Vec<Track> },
    /// The cache was wiped (sign-out); drop any library data on screen.
    Cleared,
}

enum Msg {
    AuthChecked(bool),
    SignInUrl(String),
    SignInDone(Result<(), AuthError>),
    SyncStarted,
    SyncDone(Result<SyncReport, SyncError>),
    Snapshot(Snapshot),
    Tracks { title: String, tracks: Vec<Track> },
    Notice(String),
    SignedOut,
}

#[derive(Clone)]
struct Notifier {
    tx: Sender<Msg>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Notifier {
    fn send(&self, msg: Msg) {
        // The receiver only disappears when the UI is shutting down.
        let _ = self.tx.send(msg);
        (self.repaint)();
    }
}

pub struct Library {
    rt: Handle,
    notifier: Notifier,
    rx: Receiver<Msg>,
    cache: CacheHandle,
    auth: Option<Auth>,
    open_browser: Arc<dyn Fn(&str) + Send + Sync>,

    auth_state: AuthState,
    sync_state: SyncState,
    snapshot: Snapshot,
    sign_in_url: Option<String>,
    message: Option<String>,
    view: View,

    sign_in_cancel: Option<CancellationToken>,
    sync_cancel: CancellationToken,
    sync_task: Option<JoinHandle<()>>,
}

impl Library {
    pub fn new(rt: Handle, repaint: Arc<dyn Fn() + Send + Sync>, cache: CacheHandle, auth: Option<Auth>) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut library = Self {
            rt,
            notifier: Notifier { tx, repaint },
            rx,
            cache,
            auth: None,
            open_browser: Arc::new(|url| {
                let _ = webbrowser::open(url);
            }),
            auth_state: AuthState::Unconfigured,
            sync_state: SyncState::Idle,
            snapshot: Snapshot::default(),
            sign_in_url: None,
            message: None,
            view: View::None,
            sign_in_cancel: None,
            sync_cancel: CancellationToken::new(),
            sync_task: None,
        };
        library.reload_snapshot();
        library.configure(auth);
        library
    }

    /// Replaces how the consent page is opened. The default launches the
    /// system browser; tests substitute their own.
    pub fn set_browser_opener(&mut self, opener: impl Fn(&str) + Send + Sync + 'static) {
        self.open_browser = Arc::new(opener);
    }

    // ---- state ----------------------------------------------------------

    pub fn auth_state(&self) -> AuthState {
        self.auth_state
    }

    pub fn sync_state(&self) -> SyncState {
        self.sync_state
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// The consent URL while signing in, for users whose browser did not open.
    pub fn sign_in_url(&self) -> Option<&str> {
        self.sign_in_url.as_deref()
    }

    /// The latest problem worth showing, if any.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    // ---- actions --------------------------------------------------------

    /// Sets (or replaces) the OAuth credentials and looks for a saved sign-in.
    pub fn configure(&mut self, auth: Option<Auth>) {
        self.message = None;
        self.sign_in_url = None;
        match &auth {
            None => self.auth_state = AuthState::Unconfigured,
            Some(auth) => {
                self.auth_state = AuthState::Checking;
                let tokens = Arc::clone(&auth.tokens);
                let notifier = self.notifier.clone();
                self.rt.spawn(async move {
                    notifier.send(Msg::AuthChecked(tokens.is_signed_in().await));
                });
            }
        }
        self.auth = auth;
    }

    /// Opens the browser for Google sign-in.
    pub fn sign_in(&mut self) {
        let Some(auth) = &self.auth else {
            return;
        };
        if self.auth_state != AuthState::SignedOut {
            return;
        }
        self.auth_state = AuthState::SigningIn;
        self.message = None;
        self.sign_in_url = None;

        let cancel = CancellationToken::new();
        self.sign_in_cancel = Some(cancel.clone());
        let tokens = Arc::clone(&auth.tokens);
        let notifier = self.notifier.clone();
        let opener = Arc::clone(&self.open_browser);
        self.rt.spawn(async move {
            let url_notifier = notifier.clone();
            let result = tokens
                .sign_in(&cancel, move |url| {
                    url_notifier.send(Msg::SignInUrl(url.to_string()));
                    opener(url.as_str());
                })
                .await;
            notifier.send(Msg::SignInDone(result));
        });
    }

    pub fn cancel_sign_in(&mut self) {
        if let Some(cancel) = self.sign_in_cancel.take() {
            cancel.cancel();
        }
    }

    /// Revokes the grant, forgets the saved sign-in and wipes the cached library.
    pub fn sign_out(&mut self) {
        let Some(auth) = &self.auth else {
            return;
        };
        if self.auth_state != AuthState::SignedIn {
            return;
        }

        self.sync_cancel.cancel();
        self.sync_cancel = CancellationToken::new();
        let pending_sync = self.sync_task.take();

        self.auth_state = AuthState::SignedOut;
        self.sync_state = SyncState::Idle;
        self.message = None;
        self.snapshot = Snapshot::default();
        self.view = View::None;

        let tokens = Arc::clone(&auth.tokens);
        let cache = self.cache.clone();
        let notifier = self.notifier.clone();
        self.rt.spawn(async move {
            // Let an in-flight sync finish first so it cannot write after the wipe.
            if let Some(task) = pending_sync {
                let _ = task.await;
            }
            if let Err(e) = tokens.sign_out().await {
                notifier.send(Msg::Notice(format!("Sign-out problem: {e}")));
            }
            if let Err(e) = cache.run(|c| c.clear()).await {
                notifier.send(Msg::Notice(format!("Could not clear the library cache: {e}")));
            }
            notifier.send(Msg::SignedOut);
            if let Ok(snapshot) = load_snapshot(&cache).await {
                notifier.send(Msg::Snapshot(snapshot));
            }
        });
    }

    /// Re-syncs now, regardless of how recent the last sync was.
    pub fn sync(&mut self) {
        self.spawn_sync(false);
    }

    pub fn open_liked(&mut self) {
        self.view = View::Liked;
        self.load_tracks("Liked videos".to_owned(), |c| c.liked());
    }

    pub fn open_playlist(&mut self, id: &str) {
        let title = self
            .snapshot
            .playlists
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| id.to_owned(), |p| p.title.clone());
        self.view = View::Playlist(id.to_owned());
        let id = id.to_owned();
        self.load_tracks(title, move |c| c.playlist_tracks(&id));
    }

    /// Searches the cached library; works offline and when signed out.
    pub fn search(&mut self, query: &str) {
        let query = query.trim().to_owned();
        self.view = View::None;
        let title = format!("Library: \"{query}\"");
        self.load_tracks(title, move |c| c.search_tracks(&query, SEARCH_LIMIT));
    }

    // ---- event loop -----------------------------------------------------

    /// Applies finished background work. Call once per frame.
    pub fn poll(&mut self) -> Vec<LibraryEvent> {
        let mut events = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::AuthChecked(signed_in) => {
                    if self.auth_state == AuthState::Checking {
                        self.auth_state = if signed_in { AuthState::SignedIn } else { AuthState::SignedOut };
                        if signed_in {
                            self.spawn_sync(true);
                        }
                    }
                }
                Msg::SignInUrl(url) => self.sign_in_url = Some(url),
                Msg::SignInDone(result) => {
                    self.sign_in_cancel = None;
                    self.sign_in_url = None;
                    match result {
                        Ok(()) => {
                            self.auth_state = AuthState::SignedIn;
                            self.message = None;
                            self.spawn_sync(false);
                        }
                        Err(AuthError::Cancelled) => self.auth_state = AuthState::SignedOut,
                        Err(AuthError::Timeout) => {
                            self.auth_state = AuthState::SignedOut;
                            self.message = Some("Sign-in timed out. Try again.".to_owned());
                        }
                        Err(e) => {
                            self.auth_state = AuthState::SignedOut;
                            self.message = Some(format!("Sign-in failed: {e}"));
                        }
                    }
                }
                Msg::SyncStarted => self.sync_state = SyncState::Syncing,
                Msg::SyncDone(result) => {
                    self.sync_state = SyncState::Idle;
                    match result {
                        Ok(report) if report.failed.is_empty() => self.message = None,
                        Ok(report) => {
                            self.message = Some(format!("{} item(s) could not be synced.", report.failed.len()));
                        }
                        Err(SyncError::Cancelled) => {}
                        Err(SyncError::Api(ApiError::Auth(_))) => {
                            if self.auth_state == AuthState::SignedIn {
                                self.auth_state = AuthState::SignedOut;
                            }
                            self.message = Some("Your Google sign-in expired. Please sign in again.".to_owned());
                        }
                        Err(e) => self.message = Some(format!("Sync failed: {e}")),
                    }
                }
                Msg::Snapshot(snapshot) => self.snapshot = snapshot,
                Msg::Tracks { title, tracks } => events.push(LibraryEvent::ShowTracks { title, tracks }),
                Msg::Notice(text) => self.message = Some(text),
                Msg::SignedOut => events.push(LibraryEvent::Cleared),
            }
        }
        events
    }

    // ---- internals ------------------------------------------------------

    fn spawn_sync(&mut self, only_if_stale: bool) {
        let Some(auth) = &self.auth else {
            return;
        };
        let running = self.sync_task.as_ref().is_some_and(|t| !t.is_finished());
        if self.auth_state != AuthState::SignedIn || running {
            return;
        }
        if !only_if_stale {
            self.sync_state = SyncState::Syncing;
            self.message = None;
        }

        let client = auth.client.clone();
        let cache = self.cache.clone();
        let notifier = self.notifier.clone();
        let cancel = self.sync_cancel.clone();
        self.sync_task = Some(self.rt.spawn(async move {
            if only_if_stale {
                let last = cache.run(|c| c.last_synced(RESOURCE_PLAYLISTS)).await.ok().flatten();
                if last.is_some_and(|t| now_unix().saturating_sub(t) < STALE_AFTER_SECS) {
                    return;
                }
                notifier.send(Msg::SyncStarted);
            }
            let result = sync_library(&client, &cache, &cancel).await;
            notifier.send(Msg::SyncDone(result));
            // Refresh even after a partial failure: some data may have landed.
            if let Ok(snapshot) = load_snapshot(&cache).await {
                notifier.send(Msg::Snapshot(snapshot));
            }
        }));
    }

    fn reload_snapshot(&self) {
        let cache = self.cache.clone();
        let notifier = self.notifier.clone();
        self.rt.spawn(async move {
            match load_snapshot(&cache).await {
                Ok(snapshot) => notifier.send(Msg::Snapshot(snapshot)),
                Err(e) => notifier.send(Msg::Notice(format!("Could not read the library cache: {e}"))),
            }
        });
    }

    fn load_tracks<F>(&self, title: String, query: F)
    where
        F: FnOnce(&mut Cache) -> Result<Vec<Track>, CacheError> + Send + 'static,
    {
        let cache = self.cache.clone();
        let notifier = self.notifier.clone();
        self.rt.spawn(async move {
            match cache.run(query).await {
                Ok(tracks) => notifier.send(Msg::Tracks { title, tracks }),
                Err(e) => notifier.send(Msg::Notice(format!("Could not read the library cache: {e}"))),
            }
        });
    }
}

async fn load_snapshot(cache: &CacheHandle) -> Result<Snapshot, CacheError> {
    cache
        .run(|c| {
            Ok(Snapshot {
                playlists: c.playlists()?,
                subscriptions: c.subscriptions()?,
                liked_count: c.liked_count()?,
                last_synced: c.last_synced(RESOURCE_PLAYLISTS)?,
            })
        })
        .await
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests;
