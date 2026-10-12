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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::api::{ApiError, Rating, YtMusicClient};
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
    /// Liked tracks, counted under the current music-only setting.
    pub liked_count: usize,
    pub liked_ids: HashSet<String>,
    /// When each liked video was liked (Unix seconds, 0 if unknown), to list
    /// likes from different places in the order they were made.
    pub liked_at: HashMap<String, u64>,
    /// Tracks per playlist id under the current music-only setting.
    pub playlist_counts: HashMap<String, usize>,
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
    CanLike(bool),
    RateDone,
    RateFailed { video_id: String, liked: bool, message: String, reauth: bool },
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
    music_only: bool,
    can_like: bool,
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
            music_only: true,
            can_like: false,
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

    /// Whether non-music videos are hidden (the default).
    pub fn music_only(&self) -> bool {
        self.music_only
    }

    /// Whether the saved sign-in is allowed to like songs. Sign-ins made
    /// before the `youtube` scope was requested are read-only.
    pub fn can_like(&self) -> bool {
        self.can_like
    }

    /// When `video_id` was liked, in Unix seconds; 0 when that is not known.
    pub fn liked_at(&self, video_id: &str) -> u64 {
        self.snapshot.liked_at.get(video_id).copied().unwrap_or(0)
    }

    pub fn is_liked(&self, video_id: &str) -> bool {
        self.snapshot.liked_ids.contains(video_id)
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
        self.can_like = false;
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
        self.can_like = false;
        self.message = None;
        self.snapshot = Snapshot::default();
        self.view = View::None;

        let tokens = Arc::clone(&auth.tokens);
        let cache = self.cache.clone();
        let notifier = self.notifier.clone();
        let music_only = self.music_only;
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
            if let Ok(snapshot) = load_snapshot(&cache, music_only).await {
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
        let music_only = self.music_only;
        self.load_tracks("Liked songs".to_owned(), move |c| c.liked_filtered(music_only));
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
        let music_only = self.music_only;
        self.load_tracks(title, move |c| c.playlist_tracks_filtered(&id, music_only));
    }

    /// Searches the cached library; works offline and when signed out.
    pub fn search(&mut self, query: &str) {
        let query = query.trim().to_owned();
        self.view = View::None;
        let title = format!("Library: \"{query}\"");
        let music_only = self.music_only;
        self.load_tracks(title, move |c| c.search_tracks_filtered(&query, SEARCH_LIMIT, music_only));
    }

    /// Shows or hides non-music videos, refreshing the counts and the open list.
    pub fn set_music_only(&mut self, music_only: bool) {
        if self.music_only == music_only {
            return;
        }
        self.music_only = music_only;
        self.reload_snapshot();
        match self.view.clone() {
            View::Liked => self.open_liked(),
            View::Playlist(id) => self.open_playlist(&id),
            View::None => {}
        }
    }

    /// Likes or unlikes a track on YouTube. The heart updates at once; if the
    /// request fails it is put back and a message explains why.
    pub fn set_liked(&mut self, track: Track, liked: bool) {
        if self.auth_state != AuthState::SignedIn {
            self.message = Some("Sign in to like songs.".to_owned());
            return;
        }
        if !self.can_like {
            self.message = Some(NEEDS_WRITE_ACCESS.to_owned());
            return;
        }
        let Some(client) = self.auth.as_ref().map(|auth| auth.client.clone()) else {
            return;
        };
        if self.is_liked(&track.video_id) == liked {
            return;
        }
        self.apply_liked_locally(&track.video_id, liked);
        self.message = None;

        let cache = self.cache.clone();
        let notifier = self.notifier.clone();
        self.rt.spawn(async move {
            let rating = if liked { Rating::Like } else { Rating::None };
            let applied = async {
                client.rate(&track.video_id, rating).await?;
                // YouTube answers 204 even when nothing changed, so ask what it
                // actually has. A failed check is not a failed like.
                match client.get_rating(&track.video_id).await {
                    Ok(actual) if actual != rating => Err(ApiError::Malformed(format!(
                        "YouTube accepted the request but the rating is still \"{}\"",
                        if actual == Rating::Like { "liked" } else { "not liked" }
                    ))),
                    _ => Ok(()),
                }
            };
            match applied.await {
                Ok(()) => {
                    let id = track.video_id.clone();
                    let saved = if liked {
                        cache.run(move |c| c.add_liked(&track)).await
                    } else {
                        cache.run(move |c| c.remove_liked(&id)).await
                    };
                    if let Err(e) = saved {
                        notifier.send(Msg::Notice(format!("Liked, but the offline copy was not updated: {e}")));
                    }
                    notifier.send(Msg::RateDone);
                }
                Err(e) => notifier.send(Msg::RateFailed {
                    video_id: track.video_id,
                    liked,
                    reauth: matches!(e, ApiError::Auth(_)),
                    message: like_error_message(&e),
                }),
            }
        });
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
                            self.check_can_like();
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
                            self.check_can_like();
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
                            self.message = Some(format!("{} item(s) could not be synced: {}", report.failed.len(), report.failed[0].1));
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
                Msg::CanLike(can_like) => self.can_like = can_like && self.auth_state == AuthState::SignedIn,
                Msg::RateDone => {
                    self.reload_snapshot();
                    if self.view == View::Liked {
                        self.open_liked();
                    }
                }
                Msg::RateFailed { video_id, liked, message, reauth } => {
                    // Put the heart back to what YouTube still has.
                    self.apply_liked_locally(&video_id, !liked);
                    self.message = Some(message);
                    if reauth && self.auth_state == AuthState::SignedIn {
                        self.auth_state = AuthState::SignedOut;
                        self.can_like = false;
                    }
                }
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
        let music_only = self.music_only;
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
            if let Ok(snapshot) = load_snapshot(&cache, music_only).await {
                notifier.send(Msg::Snapshot(snapshot));
            }
        }));
    }

    fn reload_snapshot(&self) {
        let cache = self.cache.clone();
        let notifier = self.notifier.clone();
        let music_only = self.music_only;
        self.rt.spawn(async move {
            match load_snapshot(&cache, music_only).await {
                Ok(snapshot) => notifier.send(Msg::Snapshot(snapshot)),
                Err(e) => notifier.send(Msg::Notice(format!("Could not read the library cache: {e}"))),
            }
        });
    }

    fn check_can_like(&self) {
        let Some(auth) = &self.auth else {
            return;
        };
        let tokens = Arc::clone(&auth.tokens);
        let notifier = self.notifier.clone();
        self.rt.spawn(async move {
            notifier.send(Msg::CanLike(tokens.can_rate().await));
        });
    }

    fn apply_liked_locally(&mut self, video_id: &str, liked: bool) {
        if liked {
            if self.snapshot.liked_ids.insert(video_id.to_owned()) {
                self.snapshot.liked_count += 1;
            }
            self.snapshot.liked_at.insert(video_id.to_owned(), now_unix());
        } else if self.snapshot.liked_ids.remove(video_id) {
            self.snapshot.liked_count = self.snapshot.liked_count.saturating_sub(1);
            self.snapshot.liked_at.remove(video_id);
        }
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

async fn load_snapshot(cache: &CacheHandle, music_only: bool) -> Result<Snapshot, CacheError> {
    cache
        .run(move |c| {
            let counts = c.counts(music_only)?;
            Ok(Snapshot {
                playlists: c.playlists()?,
                subscriptions: c.subscriptions()?,
                liked_count: counts.liked,
                liked_ids: c.liked_ids()?,
                liked_at: c.liked_times()?,
                playlist_counts: counts.playlists,
                last_synced: c.last_synced(RESOURCE_PLAYLISTS)?,
            })
        })
        .await
}

const NEEDS_WRITE_ACCESS: &str = "Liking needs an extra permission. Sign out and sign in again to grant it.";

fn like_error_message(error: &ApiError) -> String {
    match error {
        ApiError::Forbidden(reason) if reason.contains("insufficientPermissions") => NEEDS_WRITE_ACCESS.to_owned(),
        ApiError::QuotaExceeded => "YouTube's daily quota is used up; try again tomorrow.".to_owned(),
        ApiError::Auth(_) => "Your Google sign-in expired. Please sign in again.".to_owned(),
        ApiError::Malformed(detail) => format!("Could not update the like: {detail}. Try again in a moment."),
        other => format!("Could not update the like: {other}"),
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests;
