use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::auth::{MemoryStore, TokenSet, TokenStore};
use crate::models::Privacy;
use crate::testutil::{MockServer, Recorded};

fn repaint() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}

fn new_cache() -> CacheHandle {
    CacheHandle::new(Cache::open_in_memory().unwrap())
}

fn valid_token() -> TokenSet {
    TokenSet { access_token: "tok".into(), refresh_token: Some("refresh".into()), expires_at: u64::MAX / 2, scope: None }
}

fn auth_with(api: &MockServer, token_server: &MockServer, stored: Option<TokenSet>) -> (Auth, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::default());
    if let Some(tokens) = stored {
        store.save(&tokens).unwrap();
    }
    let mut cfg = OAuthConfig::google("cid", None);
    cfg.token_url = format!("{}/token", token_server.base);
    cfg.revoke_url = format!("{}/revoke", token_server.base);
    let tokens = Arc::new(TokenManager::new(OAuthClient::new(cfg), store.clone()));
    let client = YtMusicClient::new(Arc::clone(&tokens))
        .with_base_url(api.base.clone())
        .with_retry_delay(Duration::from_millis(1));
    (Auth { tokens, client }, store)
}

fn library(auth: Option<Auth>, cache: CacheHandle) -> Library {
    Library::new(Handle::current(), repaint(), cache, auth)
}

fn endpoint(req: &Recorded) -> &str {
    req.path.split('?').next().unwrap_or_default().trim_start_matches('/')
}

fn item(video: &str, title: &str) -> String {
    format!(r#"{{"snippet":{{"title":"{title}","videoOwnerChannelTitle":"Artist"}},"contentDetails":{{"videoId":"{video}"}}}}"#)
}

/// A fake account: playlists PL1 ("One") and PL2 ("Two"), one like, one subscription.
fn library_handler() -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    |req| match endpoint(req) {
        "playlists" => (
            200,
            r#"{"items":[{"id":"PL1","snippet":{"title":"One"},"contentDetails":{"itemCount":1}},
                         {"id":"PL2","snippet":{"title":"Two"},"contentDetails":{"itemCount":1}}]}"#
                .into(),
        ),
        "playlistItems" => match req.query("playlistId").as_deref() {
            Some("PL1") => (200, format!(r#"{{"items":[{}]}}"#, item("v1", "Song One"))),
            Some("PL2") => (200, format!(r#"{{"items":[{}]}}"#, item("v2", "Song Two"))),
            Some("LL") => (200, format!(r#"{{"items":[{}]}}"#, item("v3", "Liked Song"))),
            _ => (404, "{}".into()),
        },
        "videos" => (200, r#"{"items":[]}"#.into()),
        "channels" => (200, r#"{"items":[{"contentDetails":{"relatedPlaylists":{"likes":"LL"}}}]}"#.into()),
        "subscriptions" => (200, r#"{"items":[{"snippet":{"title":"Artist","resourceId":{"channelId":"UC1"}}}]}"#.into()),
        _ => (404, "{}".into()),
    }
}

fn idle_token_server() -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    |_| (200, "{}".into())
}

fn playlist(id: &str, title: &str) -> Playlist {
    Playlist {
        id: id.into(),
        title: title.into(),
        description: String::new(),
        thumbnail_url: None,
        item_count: 0,
        privacy: Privacy::Private,
    }
}

fn fully_synced(l: &Library) -> bool {
    let s = l.snapshot();
    l.auth_state() == AuthState::SignedIn && s.playlists.len() == 2 && s.liked_count == 1 && s.subscriptions.len() == 1
}

/// Polls until `done` holds, returning every event seen on the way.
async fn pump(lib: &mut Library, mut done: impl FnMut(&Library) -> bool) -> Vec<LibraryEvent> {
    let mut events = Vec::new();
    for _ in 0..600 {
        events.extend(lib.poll());
        if done(lib) {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!(
        "condition not met in time; auth={:?} sync={:?} message={:?}",
        lib.auth_state(),
        lib.sync_state(),
        lib.message()
    );
}

async fn next_show(lib: &mut Library) -> (String, Vec<Track>) {
    for _ in 0..600 {
        for event in lib.poll() {
            if let LibraryEvent::ShowTracks { title, tracks } = event {
                return (title, tracks);
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("no ShowTracks event arrived");
}

async fn synced_library() -> (Library, MockServer, MockServer, Arc<MemoryStore>, CacheHandle) {
    let api = MockServer::start(library_handler()).await;
    let token_server = MockServer::start(idle_token_server()).await;
    let (auth, store) = auth_with(&api, &token_server, Some(valid_token()));
    let cache = new_cache();
    let mut lib = library(Some(auth), cache.clone());
    pump(&mut lib, fully_synced).await;
    (lib, api, token_server, store, cache)
}

#[tokio::test]
async fn signed_in_startup_syncs_a_never_synced_library() {
    let (lib, api, ..) = synced_library().await;
    assert_eq!(lib.sync_state(), SyncState::Idle);
    assert!(lib.message().is_none());
    assert!(lib.snapshot().last_synced.is_some());
    assert!(!api.requests().is_empty());
}

#[tokio::test]
async fn a_recently_synced_library_is_not_refetched_at_startup() {
    let api = MockServer::start(library_handler()).await;
    let token_server = MockServer::start(idle_token_server()).await;
    let (auth, _) = auth_with(&api, &token_server, Some(valid_token()));
    let cache = new_cache();
    cache.run(|c| c.replace_playlists(&[playlist("P", "Cached")])).await.unwrap();

    let mut lib = library(Some(auth), cache);
    pump(&mut lib, |l| l.auth_state() == AuthState::SignedIn && l.snapshot().playlists.len() == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    lib.poll();

    assert!(api.requests().is_empty(), "stale-check should have skipped the sync");
    assert_eq!(lib.snapshot().playlists[0].title, "Cached");
    assert_eq!(lib.sync_state(), SyncState::Idle);
}

#[tokio::test]
async fn manual_sync_ignores_how_recent_the_last_one_was() {
    let (mut lib, api, ..) = synced_library().await;
    let before = api.requests().len();
    lib.sync();
    assert_eq!(lib.sync_state(), SyncState::Syncing);
    pump(&mut lib, |l| l.sync_state() == SyncState::Idle).await;
    assert!(api.requests().len() > before);
}

#[tokio::test]
async fn without_credentials_the_cached_library_is_still_shown() {
    let cache = new_cache();
    cache.run(|c| c.replace_playlists(&[playlist("P", "Cached")])).await.unwrap();
    let mut lib = library(None, cache);

    pump(&mut lib, |l| l.snapshot().playlists.len() == 1).await;
    assert_eq!(lib.auth_state(), AuthState::Unconfigured);
    lib.sign_in(); // nothing to sign in with
    assert_eq!(lib.auth_state(), AuthState::Unconfigured);
}

#[tokio::test]
async fn configuring_later_finds_the_saved_sign_in() {
    let api = MockServer::start(library_handler()).await;
    let token_server = MockServer::start(idle_token_server()).await;
    let (auth, _) = auth_with(&api, &token_server, Some(valid_token()));

    let mut lib = library(None, new_cache());
    lib.configure(Some(auth));
    assert_eq!(lib.auth_state(), AuthState::Checking);
    pump(&mut lib, fully_synced).await;
}

#[tokio::test]
async fn opening_lists_emits_their_tracks() {
    let (mut lib, ..) = synced_library().await;

    lib.open_playlist("PL1");
    let (title, tracks) = next_show(&mut lib).await;
    assert_eq!(title, "One");
    assert_eq!(tracks[0].title, "Song One");
    assert_eq!(*lib.view(), View::Playlist("PL1".into()));

    lib.open_liked();
    let (title, tracks) = next_show(&mut lib).await;
    assert_eq!(title, "Liked videos");
    assert_eq!(tracks[0].title, "Liked Song");
    assert_eq!(*lib.view(), View::Liked);

    lib.search("song");
    let (title, tracks) = next_show(&mut lib).await;
    assert_eq!(title, "Library: \"song\"");
    assert_eq!(tracks.len(), 3);
    assert_eq!(*lib.view(), View::None);
}

#[tokio::test]
async fn library_search_works_while_signed_out() {
    let (_lib, _api, _ts, _store, cache) = synced_library().await;
    // A controller with no credentials over the already-synced cache.
    let mut offline = library(None, cache);
    offline.search("song");
    let (title, tracks) = next_show(&mut offline).await;
    assert_eq!(title, "Library: \"song\"");
    assert_eq!(tracks.len(), 3);
}

#[tokio::test]
async fn sign_out_revokes_forgets_and_wipes_the_cache() {
    let (mut lib, _api, token_server, store, cache) = synced_library().await;

    lib.sign_out();
    assert_eq!(lib.auth_state(), AuthState::SignedOut);
    assert_eq!(*lib.snapshot(), Snapshot::default());

    let mut events = Vec::new();
    for _ in 0..600 {
        events.extend(lib.poll());
        if events.contains(&LibraryEvent::Cleared) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(events.contains(&LibraryEvent::Cleared));

    assert_eq!(store.load().unwrap(), None);
    let revoke = token_server.requests().into_iter().find(|r| r.path == "/revoke").expect("grant revoked");
    assert!(revoke.body.contains("token=refresh"));
    assert!(cache.run(|c| c.playlists()).await.unwrap().is_empty());
    assert_eq!(cache.run(|c| c.liked_count()).await.unwrap(), 0);
}

#[tokio::test]
async fn an_expired_sign_in_found_during_sync_returns_to_signed_out() {
    let api = MockServer::start(|_| (401, r#"{"error":{"code":401,"message":"expired"}}"#.into())).await;
    let token_server = MockServer::start(|_| (400, r#"{"error":"invalid_grant"}"#.into())).await;
    let (auth, store) = auth_with(&api, &token_server, Some(valid_token()));

    let mut lib = library(Some(auth), new_cache());
    pump(&mut lib, |l| l.auth_state() == AuthState::SignedOut && l.message().is_some()).await;
    assert!(lib.message().unwrap().contains("expired"));
    assert_eq!(lib.sync_state(), SyncState::Idle);
    assert_eq!(store.load().unwrap(), None);
}

#[tokio::test]
async fn full_browser_sign_in_round_trip() {
    let api = MockServer::start(library_handler()).await;
    let token_server = MockServer::start(|_| {
        (200, r#"{"access_token":"a","expires_in":3600,"refresh_token":"r","scope":"s"}"#.into())
    })
    .await;
    let (auth, store) = auth_with(&api, &token_server, None);

    let mut lib = library(Some(auth), new_cache());
    let consent_url = Arc::new(Mutex::new(String::new()));
    {
        let seen = Arc::clone(&consent_url);
        // A fake browser: "approves" by calling the loopback redirect.
        lib.set_browser_opener(move |url| {
            *seen.lock().unwrap() = url.to_owned();
            let params: HashMap<String, String> =
                url::Url::parse(url).unwrap().query_pairs().into_owned().collect();
            let callback = format!("{}?code=the-code&state={}", params["redirect_uri"], params["state"]);
            tokio::spawn(async move {
                let _ = reqwest::get(callback).await;
            });
        });
    }

    pump(&mut lib, |l| l.auth_state() == AuthState::SignedOut).await;
    lib.sign_in();
    assert_eq!(lib.auth_state(), AuthState::SigningIn);
    pump(&mut lib, fully_synced).await;

    assert!(lib.sign_in_url().is_none());
    assert!(lib.message().is_none());
    let url = consent_url.lock().unwrap().clone();
    assert!(url.contains("code_challenge_method=S256") && url.contains("access_type=offline"));

    let exchange = &token_server.requests()[0];
    assert!(exchange.body.contains("grant_type=authorization_code"));
    assert!(exchange.body.contains("code=the-code"));
    assert!(exchange.body.contains("code_verifier="));
    assert_eq!(store.load().unwrap().unwrap().access_token, "a");
}

#[tokio::test]
async fn cancelling_the_browser_sign_in_returns_quietly_to_signed_out() {
    let api = MockServer::start(library_handler()).await;
    let token_server = MockServer::start(idle_token_server()).await;
    let (auth, _) = auth_with(&api, &token_server, None);

    let mut lib = library(Some(auth), new_cache());
    lib.set_browser_opener(|_| {}); // the user never finishes in the browser
    pump(&mut lib, |l| l.auth_state() == AuthState::SignedOut).await;

    lib.sign_in();
    pump(&mut lib, |l| l.sign_in_url().is_some()).await;
    lib.cancel_sign_in();
    pump(&mut lib, |l| l.auth_state() == AuthState::SignedOut && l.sign_in_url().is_none()).await;
    assert!(lib.message().is_none());
}
