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

fn token_with_scope(scope: &str) -> TokenSet {
    TokenSet {
        access_token: "tok".into(),
        refresh_token: Some("refresh".into()),
        expires_at: u64::MAX / 2,
        scope: Some(scope.into()),
    }
}

fn valid_token() -> TokenSet {
    token_with_scope("https://www.googleapis.com/auth/youtube")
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
    // Ratings the fake YouTube holds; "v3" starts out liked, like in the playlist above.
    let liked = Arc::new(Mutex::new(std::collections::HashSet::from(["v3".to_owned()])));
    move |req| match endpoint(req) {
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
        "videos" => {
            // v2 ("Song Two") is not music; everything else is.
            let ids = req.query("id").unwrap_or_default();
            let items: Vec<String> = ids
                .split(',')
                .filter(|id| !id.is_empty())
                .map(|id| {
                    let category = if id == "v2" { "22" } else { "10" };
                    format!(
                        r#"{{"id":"{id}","snippet":{{"categoryId":"{category}"}},"contentDetails":{{"duration":"PT3M"}}}}"#
                    )
                })
                .collect();
            (200, format!(r#"{{"items":[{}]}}"#, items.join(",")))
        }
        "videos/rate" => {
            let id = req.query("id").unwrap_or_default();
            if req.query("rating").as_deref() == Some("like") {
                liked.lock().unwrap().insert(id);
            } else {
                liked.lock().unwrap().remove(&id);
            }
            (204, String::new())
        }
        "videos/getRating" => {
            let id = req.query("id").unwrap_or_default();
            let rating = if liked.lock().unwrap().contains(&id) { "like" } else { "none" };
            (200, format!(r#"{{"items":[{{"videoId":"{id}","rating":"{rating}"}}]}}"#))
        }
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
    panic!(
        "no ShowTracks event arrived; auth={:?} sync={:?} can_like={} view={:?} message={:?}",
        lib.auth_state(),
        lib.sync_state(),
        lib.can_like(),
        lib.view(),
        lib.message()
    );
}

async fn synced_library() -> (Library, MockServer, MockServer, Arc<MemoryStore>, CacheHandle) {
    synced_with(library_handler(), valid_token()).await
}

async fn synced_with(
    handler: impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static,
    token: TokenSet,
) -> (Library, MockServer, MockServer, Arc<MemoryStore>, CacheHandle) {
    let api = MockServer::start(handler).await;
    let token_server = MockServer::start(idle_token_server()).await;
    let (auth, store) = auth_with(&api, &token_server, Some(token));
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
    assert_eq!(title, "Liked songs");
    assert_eq!(tracks[0].title, "Liked Song");
    assert_eq!(*lib.view(), View::Liked);

    lib.search("song");
    let (title, tracks) = next_show(&mut lib).await;
    assert_eq!(title, "Library: \"song\"");
    assert_eq!(tracks.len(), 2, "\"Song Two\" is not music");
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
    assert_eq!(tracks.len(), 2);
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

fn track(id: &str, title: &str) -> Track {
    Track {
        video_id: id.into(),
        title: title.into(),
        artist: "Artist".into(),
        duration: None,
        thumbnail_url: None,
        category_id: None,
    }
}

fn rate_requests(api: &MockServer) -> Vec<Recorded> {
    api.requests().into_iter().filter(|r| endpoint(r) == "videos/rate").collect()
}

#[tokio::test]
async fn music_only_hides_other_videos_until_switched_off() {
    let (mut lib, ..) = synced_library().await;
    assert!(lib.music_only());
    assert_eq!(lib.snapshot().playlist_counts.get("PL2"), None, "PL2 holds only a non-music video");
    assert_eq!(lib.snapshot().playlist_counts["PL1"], 1);

    lib.open_playlist("PL2");
    let (_, tracks) = next_show(&mut lib).await;
    assert!(tracks.is_empty());

    // Switching the filter refreshes the open list and the counts.
    lib.set_music_only(false);
    let (title, tracks) = next_show(&mut lib).await;
    assert_eq!(title, "Two");
    assert_eq!(tracks[0].title, "Song Two");
    pump(&mut lib, |l| l.snapshot().playlist_counts.get("PL2") == Some(&1)).await;

    lib.set_music_only(true);
    let (_, tracks) = next_show(&mut lib).await;
    assert!(tracks.is_empty());
}

#[tokio::test]
async fn liking_updates_the_heart_at_once_and_is_saved_after_the_request() {
    let (mut lib, api, _ts, _store, cache) = synced_library().await;
    pump(&mut lib, |l| l.can_like()).await;
    assert!(!lib.is_liked("v1"));

    lib.set_liked(track("v1", "Song One"), true);
    assert!(lib.is_liked("v1"), "optimistic update");
    assert_eq!(lib.snapshot().liked_count, 2);

    pump(&mut lib, |l| !rate_requests(&api).is_empty() && l.snapshot().liked_count == 2 && l.is_liked("v1")).await;
    let req = &rate_requests(&api)[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.query("id").as_deref(), Some("v1"));
    assert_eq!(req.query("rating").as_deref(), Some("like"));

    let liked = cache.run(|c| c.liked()).await.unwrap();
    assert_eq!(liked[0].video_id, "v1", "newest like first");
    assert!(lib.message().is_none());
}

#[tokio::test]
async fn liking_while_viewing_liked_songs_refreshes_the_list() {
    // Bind the servers: a bare `..` would drop them and the like would find nothing to talk to.
    let (mut lib, _api, _token_server, ..) = synced_library().await;
    pump(&mut lib, |l| l.can_like()).await;
    lib.open_liked();
    let (_, tracks) = next_show(&mut lib).await;
    assert_eq!(tracks.len(), 1);

    lib.set_liked(track("v1", "Song One"), true);
    let (_, tracks) = next_show(&mut lib).await;
    assert_eq!(tracks.iter().map(|t| t.video_id.as_str()).collect::<Vec<_>>(), ["v1", "v3"]);
}

#[tokio::test]
async fn unliking_removes_the_track_everywhere() {
    let (mut lib, api, _ts, _store, cache) = synced_library().await;
    pump(&mut lib, |l| l.can_like()).await;
    assert!(lib.is_liked("v3"));

    lib.set_liked(track("v3", "Liked Song"), false);
    assert!(!lib.is_liked("v3"));
    pump(&mut lib, |l| !rate_requests(&api).is_empty() && l.snapshot().liked_count == 0).await;

    assert_eq!(rate_requests(&api)[0].query("rating").as_deref(), Some("none"));
    assert!(cache.run(|c| c.liked()).await.unwrap().is_empty());
}

#[tokio::test]
async fn liking_twice_in_a_row_sends_one_request() {
    let (mut lib, api, ..) = synced_library().await;
    pump(&mut lib, |l| l.can_like()).await;
    lib.set_liked(track("v1", "Song One"), true);
    lib.set_liked(track("v1", "Song One"), true);
    pump(&mut lib, |_| !rate_requests(&api).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(rate_requests(&api).len(), 1);
}

#[tokio::test]
async fn a_read_only_sign_in_explains_instead_of_calling_the_api() {
    let readonly = token_with_scope("https://www.googleapis.com/auth/youtube.readonly");
    let (mut lib, api, ..) = synced_with(library_handler(), readonly).await;
    // Let the permission check finish.
    tokio::time::sleep(Duration::from_millis(60)).await;
    lib.poll();
    assert!(!lib.can_like());

    lib.set_liked(track("v1", "Song One"), true);
    assert!(!lib.is_liked("v1"));
    assert!(lib.message().unwrap().contains("extra permission"));
    assert!(rate_requests(&api).is_empty());
}

#[tokio::test]
async fn a_rejected_like_puts_the_heart_back_and_says_why() {
    let base = library_handler();
    let handler = move |req: &Recorded| {
        if endpoint(req) == "videos/rate" {
            (
                403,
                r#"{"error":{"code":403,"message":"nope","errors":[{"reason":"insufficientPermissions"}]}}"#.to_owned(),
            )
        } else {
            base(req)
        }
    };
    let (mut lib, _api, _token_server, ..) = synced_with(handler, valid_token()).await;
    pump(&mut lib, |l| l.can_like()).await;

    lib.set_liked(track("v1", "Song One"), true);
    assert!(lib.is_liked("v1"));
    pump(&mut lib, |l| !l.is_liked("v1") && l.message().is_some()).await;
    assert_eq!(lib.snapshot().liked_count, 1);
    let message = lib.message().unwrap().to_owned();
    assert!(message.contains("extra permission"), "unexpected message: {message}");
}

#[tokio::test]
async fn liking_requires_being_signed_in() {
    let mut lib = library(None, new_cache());
    lib.set_liked(track("v1", "Song One"), true);
    assert!(lib.message().unwrap().contains("Sign in"));
    assert!(!lib.is_liked("v1"));
}

#[tokio::test]
async fn a_like_youtube_does_not_actually_apply_is_reverted_and_reported() {
    // The fake accepts the request (204) but keeps reporting "none".
    let base = library_handler();
    let handler = move |req: &Recorded| {
        if endpoint(req) == "videos/getRating" {
            let id = req.query("id").unwrap_or_default();
            (200, format!(r#"{{"items":[{{"videoId":"{id}","rating":"none"}}]}}"#))
        } else {
            base(req)
        }
    };
    let (mut lib, _api, _token_server, _store, cache) = synced_with(handler, valid_token()).await;
    pump(&mut lib, |l| l.can_like()).await;

    lib.set_liked(track("v1", "Song One"), true);
    assert!(lib.is_liked("v1"), "optimistic update first");
    pump(&mut lib, |l| !l.is_liked("v1") && l.message().is_some()).await;

    assert!(lib.message().unwrap().contains("still \"not liked\""), "got {:?}", lib.message());
    assert_eq!(lib.snapshot().liked_count, 1);
    assert_eq!(cache.run(|c| c.liked_count()).await.unwrap(), 1, "nothing was saved");
}

#[tokio::test]
async fn like_unlike_like_again_round_trips_with_confirmation() {
    let (mut lib, api, ..) = synced_library().await;
    pump(&mut lib, |l| l.can_like()).await;
    let ratings = |api: &MockServer| {
        rate_requests(api).iter().map(|r| r.query("rating").unwrap()).collect::<Vec<_>>()
    };

    lib.set_liked(track("v3", "Liked Song"), false);
    pump(&mut lib, |l| !l.is_liked("v3") && ratings(&api).len() == 1 && l.snapshot().liked_count == 0).await;
    lib.set_liked(track("v3", "Liked Song"), true);
    pump(&mut lib, |l| l.is_liked("v3") && ratings(&api).len() == 2 && l.snapshot().liked_count == 1).await;

    assert_eq!(ratings(&api), ["none", "like"]);
    assert!(lib.message().is_none());
    // Each change was confirmed with a getRating call.
    let confirmations = api.requests().iter().filter(|r| endpoint(r) == "videos/getRating").count();
    assert_eq!(confirmations, 2);
}
