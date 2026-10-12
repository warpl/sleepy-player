use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::auth::{MemoryStore, OAuthClient, OAuthConfig, TokenSet, TokenStore};
use crate::models::Privacy;
use crate::testutil::{MockServer, Recorded};

fn valid_tokens(access: &str) -> TokenSet {
    TokenSet {
        access_token: access.into(),
        refresh_token: Some("refresh".into()),
        expires_at: u64::MAX / 2,
        scope: None,
    }
}

fn client_for(api: &MockServer, token_server: Option<&MockServer>, access: &str) -> YtMusicClient {
    let store = Arc::new(MemoryStore::default());
    store.save(&valid_tokens(access)).unwrap();

    let mut cfg = OAuthConfig::google("cid", None);
    if let Some(ts) = token_server {
        cfg.token_url = format!("{}/token", ts.base);
    }
    let tokens = Arc::new(TokenManager::new(OAuthClient::new(cfg), store));
    YtMusicClient::new(tokens)
        .with_base_url(api.base.clone())
        .with_retry_delay(Duration::from_millis(1))
}

fn endpoint(req: &Recorded) -> &str {
    req.path.split('?').next().unwrap_or_default().trim_start_matches('/')
}

fn quota_body() -> String {
    r#"{"error":{"code":403,"message":"quota","errors":[{"reason":"quotaExceeded"}]}}"#.to_owned()
}

#[tokio::test]
async fn my_playlists_follows_pagination_and_authenticates() {
    let api = MockServer::start(|req| match req.query("pageToken").as_deref() {
        None => (
            200,
            r#"{"nextPageToken":"P2","items":[
                {"id":"PL1","snippet":{"title":"One","thumbnails":{"medium":{"url":"u1"}}},
                 "contentDetails":{"itemCount":3},"status":{"privacyStatus":"public"}}]}"#
                .into(),
        ),
        Some("P2") => (
            200,
            r#"{"items":[{"id":"PL2","snippet":{"title":"Two"},"contentDetails":{"itemCount":0},
                "status":{"privacyStatus":"private"}}]}"#
                .into(),
        ),
        Some(_) => (400, "{}".into()),
    })
    .await;

    let playlists = client_for(&api, None, "tok").my_playlists().await.unwrap();
    assert_eq!(playlists.len(), 2);
    assert_eq!(playlists[0].id, "PL1");
    assert_eq!(playlists[0].thumbnail_url.as_deref(), Some("u1"));
    assert_eq!(playlists[0].privacy, Privacy::Public);
    assert_eq!(playlists[1].title, "Two");

    let reqs = api.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].header("authorization"), Some("Bearer tok"));
    assert_eq!(reqs[0].query("mine").as_deref(), Some("true"));
    assert_eq!(reqs[0].query("maxResults").as_deref(), Some("50"));
}

#[tokio::test]
async fn playlist_tracks_skips_deleted_and_merges_durations() {
    let api = MockServer::start(|req| match endpoint(req) {
        "playlistItems" => (
            200,
            r#"{"items":[
                {"snippet":{"title":"Song A","videoOwnerChannelTitle":"Band - Topic"},"contentDetails":{"videoId":"a"}},
                {"snippet":{"title":"Deleted video"},"contentDetails":{"videoId":"gone"}},
                {"snippet":{"title":"Song B","videoOwnerChannelTitle":"Other"},"contentDetails":{"videoId":"b"}}]}"#
                .into(),
        ),
        "videos" => (
            200,
            r#"{"items":[
                {"id":"a","snippet":{"categoryId":"10"},"contentDetails":{"duration":"PT3M25S"}},
                {"id":"b","snippet":{"categoryId":"22"},"contentDetails":{"duration":"P0D"}}]}"#
                .into(),
        ),
        _ => (404, "{}".into()),
    })
    .await;

    let tracks = client_for(&api, None, "tok").playlist_tracks("PL1").await.unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].artist, "Band");
    assert_eq!(tracks[0].duration, Some(Duration::from_secs(205)));
    assert!(tracks[0].is_music());
    assert_eq!(tracks[1].duration, None);
    assert!(!tracks[1].is_music());

    // Only playable ids are looked up.
    let videos = api.requests().into_iter().find(|r| endpoint(r) == "videos").unwrap();
    assert_eq!(videos.query("id").as_deref(), Some("a,b"));
}

#[tokio::test]
async fn video_lookups_are_batched_in_fifties() {
    let items: Vec<String> = (0..120)
        .map(|i| {
            format!(r#"{{"snippet":{{"title":"t{i}","videoOwnerChannelTitle":"x"}},"contentDetails":{{"videoId":"v{i}"}}}}"#)
        })
        .collect();
    let body = format!(r#"{{"items":[{}]}}"#, items.join(","));
    let api = MockServer::start(move |req| match endpoint(req) {
        "playlistItems" => (200, body.clone()),
        _ => (200, r#"{"items":[]}"#.into()),
    })
    .await;

    let tracks = client_for(&api, None, "tok").playlist_tracks("PL").await.unwrap();
    assert_eq!(tracks.len(), 120);
    let batches: Vec<usize> = api
        .requests()
        .iter()
        .filter(|r| endpoint(r) == "videos")
        .map(|r| r.query("id").unwrap().split(',').count())
        .collect();
    assert_eq!(batches, vec![50, 50, 20]);
}

#[tokio::test]
async fn liked_music_keeps_only_the_music_category() {
    let api = MockServer::start(|req| match endpoint(req) {
        "channels" => (200, r#"{"items":[{"contentDetails":{"relatedPlaylists":{"likes":"LL"}}}]}"#.into()),
        "playlistItems" => {
            assert_eq!(req.query("playlistId").as_deref(), Some("LL"));
            (
                200,
                r#"{"items":[
                    {"snippet":{"title":"Song","videoOwnerChannelTitle":"A"},"contentDetails":{"videoId":"m"}},
                    {"snippet":{"title":"Vlog","videoOwnerChannelTitle":"B"},"contentDetails":{"videoId":"n"}}]}"#
                    .into(),
            )
        }
        "videos" => (
            200,
            r#"{"items":[
                {"id":"m","snippet":{"categoryId":"10"},"contentDetails":{"duration":"PT2M"}},
                {"id":"n","snippet":{"categoryId":"22"},"contentDetails":{"duration":"PT9M"}}]}"#
                .into(),
        ),
        _ => (404, "{}".into()),
    })
    .await;

    let client = client_for(&api, None, "tok");
    let music = client.liked_music().await.unwrap();
    assert_eq!(music.iter().map(|t| t.video_id.as_str()).collect::<Vec<_>>(), ["m"]);
    assert_eq!(client.liked_videos().await.unwrap().len(), 2);
}

#[tokio::test]
async fn liked_videos_is_empty_when_there_is_no_likes_playlist() {
    let api = MockServer::start(|req| match endpoint(req) {
        "channels" => (200, r#"{"items":[{"contentDetails":{"relatedPlaylists":{"likes":"LL"}}}]}"#.into()),
        _ => (404, r#"{"error":{"code":404,"message":"playlistNotFound"}}"#.into()),
    })
    .await;
    assert!(client_for(&api, None, "tok").liked_videos().await.unwrap().is_empty());
}

#[tokio::test]
async fn subscriptions_map_to_channels() {
    let api = MockServer::start(|_| {
        (
            200,
            r#"{"items":[{"snippet":{"title":"Artist","resourceId":{"channelId":"UC1"},
                "thumbnails":{"default":{"url":"t"}}}},
                {"snippet":{"title":"Broken","resourceId":{}}}]}"#
                .into(),
        )
    })
    .await;
    let channels = client_for(&api, None, "tok").subscriptions().await.unwrap();
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0].id, "UC1");
    assert_eq!(channels[0].thumbnail_url.as_deref(), Some("t"));
}

#[tokio::test]
async fn search_decodes_entities_and_clamps_the_limit() {
    let api = MockServer::start(|req| match endpoint(req) {
        "search" => (
            200,
            r#"{"items":[{"id":{"videoId":"s1"},"snippet":{"title":"Rock &amp; Roll","channelTitle":"Band &#39;s - Topic"}},
                {"id":{"kind":"youtube#channel"},"snippet":{"title":"not a video"}}]}"#
                .into(),
        ),
        _ => (200, r#"{"items":[{"id":"s1","snippet":{"categoryId":"10"},"contentDetails":{"duration":"PT1M"}}]}"#.into()),
    })
    .await;

    let tracks = client_for(&api, None, "tok").search_music("rock", 200).await.unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].title, "Rock & Roll");
    assert_eq!(tracks[0].artist, "Band 's");
    assert_eq!(tracks[0].duration, Some(Duration::from_secs(60)));

    let search = api.requests().into_iter().find(|r| endpoint(r) == "search").unwrap();
    assert_eq!(search.query("maxResults").as_deref(), Some("50"));
    assert_eq!(search.query("videoCategoryId").as_deref(), Some("10"));
    assert_eq!(search.query("q").as_deref(), Some("rock"));
}

#[tokio::test]
async fn unauthorized_triggers_one_refresh_and_a_retry() {
    let token_server = MockServer::start(|_| (200, r#"{"access_token":"fresh","expires_in":3600}"#.into())).await;
    let api = MockServer::start(|req| match req.header("authorization") {
        Some("Bearer fresh") => (200, r#"{"items":[]}"#.into()),
        _ => (401, r#"{"error":{"code":401,"message":"expired"}}"#.into()),
    })
    .await;

    let playlists = client_for(&api, Some(&token_server), "stale").my_playlists().await.unwrap();
    assert!(playlists.is_empty());
    assert_eq!(api.requests().len(), 2);
    assert_eq!(token_server.requests().len(), 1);
}

#[tokio::test]
async fn persistent_unauthorized_is_reported_not_looped() {
    let token_server = MockServer::start(|_| (200, r#"{"access_token":"also-bad","expires_in":3600}"#.into())).await;
    let api = MockServer::start(|_| (401, r#"{"error":{"code":401,"message":"nope"}}"#.into())).await;

    let err = client_for(&api, Some(&token_server), "stale").my_playlists().await.unwrap_err();
    assert!(matches!(err, ApiError::Auth(AuthError::ReauthRequired)), "got {err:?}");
    assert_eq!(api.requests().len(), 2);
}

#[tokio::test]
async fn quota_errors_are_distinguished_and_not_retried() {
    let api = MockServer::start(|_| (403, quota_body())).await;
    let err = client_for(&api, None, "tok").my_playlists().await.unwrap_err();
    assert!(matches!(err, ApiError::QuotaExceeded), "got {err:?}");
    assert_eq!(api.requests().len(), 1);
}

#[tokio::test]
async fn other_forbidden_errors_keep_their_reason() {
    let api = MockServer::start(|_| {
        (403, r#"{"error":{"code":403,"message":"scope","errors":[{"reason":"insufficientPermissions"}]}}"#.into())
    })
    .await;
    match client_for(&api, None, "tok").my_playlists().await.unwrap_err() {
        ApiError::Forbidden(msg) => assert!(msg.contains("insufficientPermissions")),
        other => panic!("got {other:?}"),
    }
}

#[tokio::test]
async fn transient_server_errors_are_retried_with_backoff() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let api = MockServer::start(move |_| {
        if counter.fetch_add(1, Ordering::SeqCst) < 2 {
            (503, r#"{"error":{"code":503,"message":"backend"}}"#.into())
        } else {
            (200, r#"{"items":[]}"#.into())
        }
    })
    .await;

    assert!(client_for(&api, None, "tok").my_playlists().await.unwrap().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn persistent_server_errors_give_up_after_three_attempts() {
    let api = MockServer::start(|_| (500, r#"{"error":{"code":500,"message":"boom"}}"#.into())).await;
    let err = client_for(&api, None, "tok").my_playlists().await.unwrap_err();
    assert!(matches!(err, ApiError::Http { status: 500, .. }), "got {err:?}");
    assert_eq!(api.requests().len(), 3);
}

#[tokio::test]
async fn a_stuck_page_token_is_an_error_not_an_endless_loop() {
    let api = MockServer::start(|_| (200, r#"{"nextPageToken":"same","items":[]}"#.into())).await;
    let err = client_for(&api, None, "tok").my_playlists().await.unwrap_err();
    assert!(matches!(err, ApiError::Malformed(_)), "got {err:?}");
    assert_eq!(api.requests().len(), 2);
}

#[tokio::test]
async fn signed_out_clients_fail_before_touching_the_network() {
    let api = MockServer::start(|_| (200, "{}".into())).await;
    let tokens = Arc::new(TokenManager::new(
        OAuthClient::new(OAuthConfig::google("cid", None)),
        Arc::new(MemoryStore::default()),
    ));
    let client = YtMusicClient::new(tokens).with_base_url(api.base.clone());
    assert!(matches!(client.my_playlists().await, Err(ApiError::Auth(AuthError::NotSignedIn))));
    assert!(api.requests().is_empty());
}

#[tokio::test]
async fn get_rating_reports_like_none_and_unknown_videos() {
    let api = MockServer::start(|req| match req.query("id").as_deref() {
        Some("liked") => (200, r#"{"items":[{"videoId":"liked","rating":"like"}]}"#.into()),
        Some("plain") => (200, r#"{"items":[{"videoId":"plain","rating":"none"}]}"#.into()),
        Some("disliked") => (200, r#"{"items":[{"videoId":"disliked","rating":"dislike"}]}"#.into()),
        _ => (200, r#"{"items":[]}"#.into()),
    })
    .await;
    let client = client_for(&api, None, "tok");
    assert_eq!(client.get_rating("liked").await.unwrap(), Rating::Like);
    assert_eq!(client.get_rating("plain").await.unwrap(), Rating::None);
    assert_eq!(client.get_rating("disliked").await.unwrap(), Rating::None);
    assert!(matches!(client.get_rating("gone").await, Err(ApiError::NotFound(_))));
    assert_eq!(endpoint(&api.requests()[0]), "videos/getRating");
}

#[tokio::test]
async fn rate_posts_the_video_and_rating() {
    let api = MockServer::start(|_| (204, String::new())).await;
    let client = client_for(&api, None, "tok");

    client.rate("vid1", Rating::Like).await.unwrap();
    client.rate("vid1", Rating::None).await.unwrap();

    let reqs = api.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(endpoint(&reqs[0]), "videos/rate");
    assert_eq!(reqs[0].query("id").as_deref(), Some("vid1"));
    assert_eq!(reqs[0].query("rating").as_deref(), Some("like"));
    assert_eq!(reqs[0].header("authorization"), Some("Bearer tok"));
    // Google answers 411 "Length Required" to a bodiless POST without this header.
    assert_eq!(reqs[0].header("content-length"), Some("0"));
    assert_eq!(reqs[1].query("rating").as_deref(), Some("none"));
}

#[tokio::test]
async fn rate_refreshes_an_expired_token_and_retries() {
    let token_server = MockServer::start(|_| (200, r#"{"access_token":"fresh","expires_in":3600}"#.into())).await;
    let api = MockServer::start(|req| match req.header("authorization") {
        Some("Bearer fresh") => (204, String::new()),
        _ => (401, r#"{"error":{"code":401,"message":"expired"}}"#.into()),
    })
    .await;

    client_for(&api, Some(&token_server), "stale").rate("v", Rating::Like).await.unwrap();
    assert_eq!(api.requests().len(), 2);
}

#[tokio::test]
async fn rate_with_a_read_only_token_reports_missing_permission() {
    let api = MockServer::start(|_| {
        (403, r#"{"error":{"code":403,"message":"Insufficient Permission","errors":[{"reason":"insufficientPermissions"}]}}"#.into())
    })
    .await;
    match client_for(&api, None, "tok").rate("v", Rating::Like).await.unwrap_err() {
        ApiError::Forbidden(msg) => assert!(msg.contains("insufficientPermissions")),
        other => panic!("got {other:?}"),
    }
    assert_eq!(api.requests().len(), 1, "permission errors are not retried");
}

#[tokio::test]
async fn dropped_connections_are_retried_for_reads_and_for_rating() {
    // The first two connections are closed without an answer, like a stale
    // keep-alive connection the server gave up on.
    let api = MockServer::start_dropping(2, |_| (200, r#"{"items":[]}"#.into())).await;
    let client = client_for(&api, None, "tok");
    assert!(client.my_playlists().await.unwrap().is_empty());
    assert_eq!(api.requests().len(), 1, "succeeded on the third connection");

    let api = MockServer::start_dropping(1, |_| (204, String::new())).await;
    client_for(&api, None, "tok").rate("v", Rating::Like).await.unwrap();
    assert_eq!(api.requests().len(), 1);
}

#[tokio::test]
async fn connections_that_keep_dropping_give_up_with_a_network_error() {
    let api = MockServer::start_dropping(10, |_| (200, "{}".into())).await;
    let err = client_for(&api, None, "tok").rate("v", Rating::Like).await.unwrap_err();
    assert!(matches!(err, ApiError::Network(_)), "got {err:?}");
}

#[tokio::test]
async fn http_errors_without_a_json_body_still_say_what_happened() {
    let api = MockServer::start(|_| (411, "<html>Length Required</html>".into())).await;
    match client_for(&api, None, "tok").my_playlists().await.unwrap_err() {
        ApiError::Http { status: 411, message } => assert_eq!(message, "Length Required"),
        other => panic!("got {other:?}"),
    }
}

#[tokio::test]
async fn an_account_without_a_channel_has_no_playlists_instead_of_an_error() {
    let api = MockServer::start(|_| {
        (404, r#"{"error":{"code":404,"message":"Channel not found.","errors":[{"reason":"channelNotFound"}]}}"#.into())
    })
    .await;
    assert!(client_for(&api, None, "tok").my_playlists().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_not_found_error_says_which_request_and_why() {
    let api = MockServer::start(|_| {
        (404, r#"{"error":{"code":404,"message":"Playlist not found.","errors":[{"reason":"playlistNotFound"}]}}"#.into())
    })
    .await;
    let error = client_for(&api, None, "tok").playlist_tracks("PLgone").await.unwrap_err();
    let text = error.to_string();
    assert!(text.contains("playlistItems") && text.contains("playlistNotFound"), "{text}");
}
