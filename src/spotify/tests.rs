use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::auth::{MemoryStore, TokenSet, TokenStore};
use crate::testutil::{MockServer, Recorded};

fn client_for(api: &MockServer, access: &str) -> SpotifyClient {
    let store = Arc::new(MemoryStore::default());
    store
        .save(&TokenSet { access_token: access.into(), refresh_token: Some("r".into()), expires_at: u64::MAX / 2, scope: None })
        .unwrap();
    let tokens = Arc::new(TokenManager::new(OAuthClient::new(OAuthConfig::spotify("cid")), store));
    SpotifyClient::new(tokens).with_base_url(api.base.clone()).with_retry_delay(Duration::from_millis(1))
}

fn endpoint(req: &Recorded) -> &str {
    req.path.split('?').next().unwrap_or_default().trim_start_matches('/')
}

const TRACK: &str = r#"{"id":"t1","name":"Neon Skyline","type":"track","duration_ms":214000,
    "artists":[{"name":"Mira Vale"},{"name":"Orbit Kid"}],
    "album":{"name":"Late Night","images":[{"url":"big","width":640},{"url":"mid","width":300},{"url":"tiny","width":64}]}}"#;

#[test]
fn a_track_object_becomes_a_song() {
    let song = parse_track(&serde_json::from_str(TRACK).unwrap()).unwrap();
    assert_eq!(song.title, "Neon Skyline");
    assert_eq!(song.artist_line(), "Mira Vale, Orbit Kid");
    assert_eq!(song.album, "Late Night");
    assert_eq!(song.duration, Some(Duration::from_secs(214)));
    assert_eq!(song.image.as_deref(), Some("mid"), "the smallest image that is still sharp");
    assert_eq!(song.url(), "https://open.spotify.com/track/t1");
}

#[test]
fn podcasts_local_files_and_empty_entries_are_skipped() {
    let parse = |s: &str| parse_track(&serde_json::from_str(s).unwrap());
    assert!(parse(r#"{"id":"e1","name":"Episode","type":"episode"}"#).is_none());
    assert!(parse(r#"{"id":"l1","name":"My file","type":"track","is_local":true}"#).is_none());
    assert!(parse(r#"{"name":"No id","type":"track"}"#).is_none());
    assert!(parse("null").is_none());
    // Missing optional parts still give a song.
    let bare = parse(r#"{"id":"b","name":"Bare"}"#).unwrap();
    assert_eq!((bare.artists.len(), bare.duration, bare.image), (0, None, None));
}

#[test]
fn playlists_read_their_count_from_either_shape() {
    let old = parse_playlist(&serde_json::from_str(r#"{"id":"p","name":"A","owner":{"display_name":"Me"},"tracks":{"total":7}}"#).unwrap()).unwrap();
    let new = parse_playlist(&serde_json::from_str(r#"{"id":"p","name":"A","items":{"total":9}}"#).unwrap()).unwrap();
    assert_eq!((old.tracks, old.owner.as_str()), (7, "Me"));
    assert_eq!(new.tracks, 9);
}

#[test]
fn the_client_id_check_matches_spotify_ids() {
    assert!(SpotifyConfig::new(" 0123456789abcdef0123456789abcdef \n").is_plausible());
    assert!(!SpotifyConfig::new("not-a-client-id").is_plausible());
    assert!(!SpotifyConfig::new("").is_plausible());
}

#[test]
fn the_consent_url_asks_for_library_scopes_and_the_fixed_redirect() {
    let oauth = OAuthClient::new(OAuthConfig::spotify("cid"));
    assert_eq!(oauth.redirect_port(), 8888);
    let url = oauth.authorization_url("http://127.0.0.1:8888/callback", "st", "ch");
    let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(url.host_str(), Some("accounts.spotify.com"));
    assert_eq!(pairs["scope"], "user-library-read playlist-read-private playlist-read-collaborative");
    assert_eq!(pairs["code_challenge_method"], "S256");
    assert!(!pairs.contains_key("access_type"), "Google-only parameters are not sent");
}

#[tokio::test]
async fn liked_tracks_follow_pages_and_send_the_token() {
    let api = MockServer::start(|req| {
        assert_eq!(endpoint(req), "me/tracks");
        match req.query("offset").as_deref() {
            Some("0") => (200, format!(r#"{{"next":"more","items":[{{"track":{TRACK}}},{{"track":null}}]}}"#)),
            Some("50") => (200, r#"{"next":null,"items":[{"track":{"id":"t2","name":"Two","type":"track","artists":[]}}]}"#.into()),
            other => panic!("unexpected offset {other:?}"),
        }
    })
    .await;
    // The first page has fewer than 50 entries, but `next` says more follow.
    let songs = client_for(&api, "tok").liked_tracks().await.unwrap();
    assert_eq!(songs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["t1", "t2"]);
    let requests = api.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].header("authorization"), Some("Bearer tok"));
    assert_eq!(requests[0].query("limit").as_deref(), Some("50"));
}

#[tokio::test]
async fn playlists_and_their_songs_load() {
    let api = MockServer::start(|req| match endpoint(req) {
        "me/playlists" => (200, r#"{"next":null,"items":[{"id":"p1","name":"Mix","owner":{"display_name":"Me"},"tracks":{"total":1}}]}"#.into()),
        "playlists/p1/items" => (200, format!(r#"{{"next":null,"items":[{{"item":{TRACK}}}]}}"#)),
        other => panic!("unexpected {other}"),
    })
    .await;
    let client = client_for(&api, "tok");
    let lists = client.playlists().await.unwrap();
    assert_eq!((lists[0].name.as_str(), lists[0].tracks), ("Mix", 1));
    let songs = client.playlist_tracks("p1").await.unwrap();
    assert_eq!(songs[0].title, "Neon Skyline", "the newer `item` wrapper is understood");
}

#[tokio::test]
async fn playlist_songs_fall_back_to_the_older_endpoint() {
    let api = MockServer::start(|req| match endpoint(req) {
        "playlists/p1/items" => (404, r#"{"error":{"status":404,"message":"Not found"}}"#.into()),
        "playlists/p1/tracks" => (200, format!(r#"{{"next":null,"items":[{{"track":{TRACK}}}]}}"#)),
        other => panic!("unexpected {other}"),
    })
    .await;
    let songs = client_for(&api, "tok").playlist_tracks("p1").await.unwrap();
    assert_eq!(songs.len(), 1);
}

#[tokio::test]
async fn search_asks_for_tracks_only() {
    let api = MockServer::start(|req| {
        assert_eq!(endpoint(req), "search");
        assert_eq!(req.query("q").as_deref(), Some("neon sky"));
        assert_eq!(req.query("type").as_deref(), Some("track"));
        (200, format!(r#"{{"tracks":{{"items":[{TRACK}]}}}}"#))
    })
    .await;
    let songs = client_for(&api, "tok").search("neon sky", 20).await.unwrap();
    assert_eq!(songs.len(), 1);
}

#[tokio::test]
async fn rate_limits_are_waited_out_and_retried() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let api = MockServer::start(move |_| {
        if seen.fetch_add(1, Ordering::SeqCst) == 0 {
            (429, r#"{"error":{"status":429,"message":"slow down"}}"#.into())
        } else {
            (200, r#"{"display_name":"Sam"}"#.into())
        }
    })
    .await;
    assert_eq!(client_for(&api, "tok").display_name().await.unwrap(), "Sam");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_rejected_token_means_sign_in_again() {
    let api = MockServer::start(|_| (401, r#"{"error":{"status":401,"message":"The access token expired"}}"#.into())).await;
    // The refresh also fails (no token server), so the user has to sign in again.
    let err = client_for(&api, "tok").display_name().await.unwrap_err();
    assert!(matches!(err, SpotifyError::Auth(_) | SpotifyError::Network(_)), "{err:?}");
}

#[tokio::test]
async fn other_errors_carry_spotifys_message() {
    let api = MockServer::start(|_| (403, r#"{"error":{"status":403,"message":"Check settings on developer.spotify.com/dashboard"}}"#.into())).await;
    match client_for(&api, "tok").playlists().await.unwrap_err() {
        SpotifyError::Http { status: 403, message } => assert!(message.contains("dashboard")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_config_file_round_trips() {
    let path = std::env::temp_dir().join(format!("ytmusic-spotify-{}", std::process::id())).join("spotify.json");
    assert_eq!(SpotifyConfig::load_from(&path), None);
    let config = SpotifyConfig::new("0123456789abcdef0123456789abcdef");
    config.save_to(&path).unwrap();
    assert_eq!(SpotifyConfig::load_from(&path), Some(config));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
