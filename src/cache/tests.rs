use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::*;
use crate::api::{ApiError, YtMusicClient};
use crate::auth::{MemoryStore, OAuthClient, OAuthConfig, TokenManager, TokenSet, TokenStore};
use crate::testutil::{MockServer, Recorded};

fn playlist(id: &str, title: &str) -> Playlist {
    Playlist {
        id: id.into(),
        title: title.into(),
        description: String::new(),
        thumbnail_url: Some(format!("thumb-{id}")),
        item_count: 2,
        privacy: Privacy::Private,
    }
}

fn track(id: &str, title: &str, artist: &str) -> Track {
    Track {
        video_id: id.into(),
        title: title.into(),
        artist: artist.into(),
        duration: Some(Duration::from_millis(215_500)),
        thumbnail_url: None,
        category_id: Some("10".into()),
    }
}

fn cache() -> Cache {
    Cache::open_in_memory().unwrap()
}

#[test]
fn playlists_round_trip_in_order() {
    let mut c = cache();
    c.replace_playlists(&[playlist("B", "Second"), playlist("A", "First")]).unwrap();
    let ids: Vec<_> = c.playlists().unwrap().into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["B", "A"]); // API order, not alphabetical
    assert_eq!(c.playlists().unwrap()[0].thumbnail_url.as_deref(), Some("thumb-B"));
    assert!(c.last_synced(RESOURCE_PLAYLISTS).unwrap().is_some());
}

#[test]
fn tracks_keep_order_duplicates_and_millisecond_durations() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "Mix")]).unwrap();
    let tracks = vec![track("a", "Alpha", "X"), track("b", "Beta", "Y"), track("a", "Alpha", "X")];
    c.replace_playlist_tracks("P", &tracks).unwrap();

    let back = c.playlist_tracks("P").unwrap();
    assert_eq!(back, tracks);
    assert_eq!(back[0].duration, Some(Duration::from_millis(215_500)));
}

#[test]
fn replacing_tracks_removes_old_ones_and_prunes_orphans() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "Mix")]).unwrap();
    c.replace_playlist_tracks("P", &[track("a", "Alpha", "X"), track("b", "Beta", "Y")]).unwrap();
    c.replace_playlist_tracks("P", &[track("b", "Beta", "Y")]).unwrap();

    assert_eq!(c.playlist_tracks("P").unwrap().len(), 1);
    // "Alpha" is referenced nowhere now, so it can't show up in search either.
    assert!(c.search_tracks("alpha", 10).unwrap().is_empty());
}

#[test]
fn removed_playlists_disappear_with_their_tracks() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "One"), playlist("Q", "Two")]).unwrap();
    c.replace_playlist_tracks("P", &[track("a", "Alpha", "X")]).unwrap();
    c.replace_playlist_tracks("Q", &[track("b", "Beta", "Y")]).unwrap();

    c.replace_playlists(&[playlist("Q", "Two")]).unwrap();
    assert_eq!(c.playlists().unwrap().len(), 1);
    assert!(c.playlist_tracks("P").unwrap().is_empty());
    assert_eq!(c.last_synced(&playlist_resource("P")).unwrap(), None);
    assert!(c.search_tracks("alpha", 10).unwrap().is_empty());
    assert_eq!(c.search_tracks("beta", 10).unwrap().len(), 1);
}

#[test]
fn updating_a_playlist_keeps_its_cached_tracks() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "Old title")]).unwrap();
    c.replace_playlist_tracks("P", &[track("a", "Alpha", "X")]).unwrap();
    c.replace_playlists(&[playlist("P", "New title")]).unwrap();

    assert_eq!(c.playlists().unwrap()[0].title, "New title");
    assert_eq!(c.playlist_tracks("P").unwrap().len(), 1);
}

#[test]
fn tracks_for_an_unknown_playlist_are_rejected() {
    let mut c = cache();
    let err = c.replace_playlist_tracks("nope", &[track("a", "A", "X")]).unwrap_err();
    assert!(matches!(err, CacheError::UnknownPlaylist(id) if id == "nope"));
}

#[test]
fn a_track_shared_by_playlist_and_likes_survives_until_both_drop_it() {
    let mut c = cache();
    let shared = track("s", "Shared", "X");
    c.replace_playlists(&[playlist("P", "Mix")]).unwrap();
    c.replace_playlist_tracks("P", std::slice::from_ref(&shared)).unwrap();
    c.replace_liked(std::slice::from_ref(&shared)).unwrap();

    c.replace_playlist_tracks("P", &[]).unwrap();
    assert_eq!(c.liked().unwrap(), vec![shared]);

    c.replace_liked(&[]).unwrap();
    assert!(c.search_tracks("shared", 10).unwrap().is_empty());
}

#[test]
fn subscriptions_round_trip_and_tolerate_duplicates() {
    let mut c = cache();
    let ch = |id: &str, t: &str| Channel { id: id.into(), title: t.into(), thumbnail_url: None };
    c.replace_subscriptions(&[ch("1", "One"), ch("2", "Two"), ch("1", "One again")]).unwrap();
    let titles: Vec<_> = c.subscriptions().unwrap().into_iter().map(|c| c.title).collect();
    assert_eq!(titles, ["One", "Two"]);
}

#[test]
fn search_requires_every_word_and_matches_title_or_artist() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "Mix")]).unwrap();
    c.replace_playlist_tracks(
        "P",
        &[track("1", "Blue Monday", "New Order"), track("2", "Blue Jeans", "Lana Del Rey"), track("3", "Other", "Blue Man")],
    )
    .unwrap();

    assert_eq!(c.search_tracks("blue", 10).unwrap().len(), 3);
    assert_eq!(c.search_tracks("BLUE order", 10).unwrap().len(), 1);
    assert_eq!(c.search_tracks("lana jeans", 10).unwrap()[0].video_id, "2");
    assert!(c.search_tracks("blue zzz", 10).unwrap().is_empty());
    assert!(c.search_tracks("   ", 10).unwrap().is_empty());
    assert_eq!(c.search_tracks("blue", 2).unwrap().len(), 2);
}

#[test]
fn search_treats_like_wildcards_literally() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "Mix")]).unwrap();
    c.replace_playlist_tracks("P", &[track("1", "100% Pure", "A"), track("2", "Some_Thing", "B"), track("3", "Plain", "C")])
        .unwrap();

    assert_eq!(c.search_tracks("100%", 10).unwrap().len(), 1);
    assert_eq!(c.search_tracks("%", 10).unwrap().len(), 1);
    assert_eq!(c.search_tracks("_", 10).unwrap().len(), 1);
    // Injection attempts are just text.
    assert!(c.search_tracks("'; DROP TABLE tracks; --", 10).unwrap().is_empty());
    assert_eq!(c.search_tracks("plain", 10).unwrap().len(), 1);
}

#[test]
fn data_survives_reopening_the_database_file() {
    let dir = std::env::temp_dir().join(format!("ytmusic-cache-test-{}", std::process::id()));
    let path = dir.join("nested").join("library.db");
    {
        let mut c = Cache::open(&path).unwrap();
        c.replace_playlists(&[playlist("P", "Persisted")]).unwrap();
    }
    let c = Cache::open(&path).unwrap();
    assert_eq!(c.playlists().unwrap()[0].title, "Persisted");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn databases_from_newer_versions_are_refused() {
    let dir = std::env::temp_dir().join(format!("ytmusic-cache-future-{}", std::process::id()));
    let path = dir.join("library.db");
    std::fs::create_dir_all(&dir).unwrap();
    Connection::open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();

    assert!(matches!(Cache::open(&path), Err(CacheError::SchemaTooNew { found: 99, .. })));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clear_removes_everything_and_the_cache_stays_usable() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "Mix")]).unwrap();
    c.replace_playlist_tracks("P", &[track("a", "Alpha", "X")]).unwrap();
    c.replace_liked(&[track("b", "Beta", "Y")]).unwrap();
    c.replace_subscriptions(&[Channel { id: "1".into(), title: "One".into(), thumbnail_url: None }]).unwrap();
    assert_eq!(c.liked_count().unwrap(), 1);

    c.clear().unwrap();
    assert!(c.playlists().unwrap().is_empty());
    assert!(c.subscriptions().unwrap().is_empty());
    assert_eq!(c.liked_count().unwrap(), 0);
    assert!(c.search_tracks("a", 10).unwrap().is_empty());
    assert_eq!(c.last_synced(RESOURCE_PLAYLISTS).unwrap(), None);

    c.replace_playlists(&[playlist("Q", "Fresh")]).unwrap();
    assert_eq!(c.playlists().unwrap().len(), 1);
}

fn typed(id: &str, title: &str, category: Option<&str>) -> Track {
    let mut t = track(id, title, "Artist");
    t.category_id = category.map(str::to_owned);
    t
}

#[test]
fn music_only_hides_known_non_music_but_keeps_unclassified_tracks() {
    let mut c = cache();
    c.replace_playlists(&[playlist("P", "Mix")]).unwrap();
    let tracks = [typed("m", "Song", Some("10")), typed("v", "Vlog", Some("22")), typed("u", "Unknown", None)];
    c.replace_playlist_tracks("P", &tracks).unwrap();
    c.replace_liked(&tracks).unwrap();

    let ids = |v: Vec<Track>| v.into_iter().map(|t| t.video_id).collect::<Vec<_>>();
    assert_eq!(ids(c.playlist_tracks_filtered("P", true).unwrap()), ["m", "u"]);
    assert_eq!(ids(c.playlist_tracks_filtered("P", false).unwrap()), ["m", "v", "u"]);
    assert_eq!(ids(c.liked_filtered(true).unwrap()), ["m", "u"]);
    assert_eq!(ids(c.search_tracks_filtered("", 10, true).unwrap()), Vec::<String>::new());
    assert_eq!(c.search_tracks_filtered("o", 10, true).unwrap().len(), 2); // Song, Unknown
    assert_eq!(c.search_tracks_filtered("o", 10, false).unwrap().len(), 3); // + Vlog

    let music = c.counts(true).unwrap();
    assert_eq!((music.liked, music.playlists["P"]), (2, 2));
    let all = c.counts(false).unwrap();
    assert_eq!((all.liked, all.playlists["P"]), (3, 3));
}

#[test]
fn liking_puts_the_track_first_and_unliking_removes_it() {
    let mut c = cache();
    c.replace_liked(&[typed("a", "Alpha", Some("10")), typed("b", "Beta", Some("10"))]).unwrap();

    c.add_liked(&typed("n", "New", None)).unwrap();
    let ids: Vec<_> = c.liked().unwrap().into_iter().map(|t| t.video_id).collect();
    assert_eq!(ids, ["n", "a", "b"]);

    c.add_liked(&typed("n", "New", None)).unwrap(); // idempotent
    assert_eq!(c.liked_count().unwrap(), 3);

    c.add_liked(&typed("a", "Alpha", Some("10"))).unwrap(); // re-like moves it up
    let ids: Vec<_> = c.liked().unwrap().into_iter().map(|t| t.video_id).collect();
    assert_eq!(ids, ["a", "n", "b"]);

    assert!(c.liked_ids().unwrap().contains("n"));
    c.remove_liked("n").unwrap();
    assert!(!c.liked_ids().unwrap().contains("n"));
    assert!(c.search_tracks("new", 10).unwrap().is_empty(), "orphaned track pruned");
    c.remove_liked("missing").unwrap(); // harmless
}

#[test]
fn likes_work_on_an_empty_cache() {
    let mut c = cache();
    c.add_liked(&typed("a", "Alpha", None)).unwrap();
    c.add_liked(&typed("b", "Beta", None)).unwrap();
    let ids: Vec<_> = c.liked().unwrap().into_iter().map(|t| t.video_id).collect();
    assert_eq!(ids, ["b", "a"]);
}

// ---- sync ---------------------------------------------------------------

fn client_for(api: &MockServer) -> YtMusicClient {
    let store = Arc::new(MemoryStore::default());
    store
        .save(&TokenSet { access_token: "tok".into(), refresh_token: None, expires_at: u64::MAX / 2, scope: None })
        .unwrap();
    let tokens = Arc::new(TokenManager::new(OAuthClient::new(OAuthConfig::google("cid", None)), store));
    YtMusicClient::new(tokens).with_base_url(api.base.clone()).with_retry_delay(Duration::from_millis(1))
}

fn endpoint(req: &Recorded) -> &str {
    req.path.split('?').next().unwrap_or_default().trim_start_matches('/')
}

fn item(video: &str, title: &str) -> String {
    format!(r#"{{"snippet":{{"title":"{title}","videoOwnerChannelTitle":"Artist"}},"contentDetails":{{"videoId":"{video}"}}}}"#)
}

/// A fake library: playlists PL1 and PL2, one like, one subscription.
fn library_handler(fail_pl2: bool) -> impl Fn(&Recorded) -> (u16, String) + Send + Sync + 'static {
    move |req| match endpoint(req) {
        "playlists" => (
            200,
            r#"{"items":[{"id":"PL1","snippet":{"title":"One"},"contentDetails":{"itemCount":1}},
                         {"id":"PL2","snippet":{"title":"Two"},"contentDetails":{"itemCount":1}}]}"#
                .into(),
        ),
        "playlistItems" => match req.query("playlistId").as_deref() {
            Some("PL1") => (200, format!(r#"{{"items":[{}]}}"#, item("v1", "Song One"))),
            Some("PL2") if fail_pl2 => (500, r#"{"error":{"code":500,"message":"boom"}}"#.into()),
            Some("PL2") => (200, format!(r#"{{"items":[{}]}}"#, item("v2", "Song Two"))),
            Some("LL") => (200, format!(r#"{{"items":[{}]}}"#, item("v3", "Liked Song"))),
            _ => (404, "{}".into()),
        },
        "videos" => (200, r#"{"items":[]}"#.into()),
        "channels" => (200, r#"{"items":[{"contentDetails":{"relatedPlaylists":{"likes":"LL"}}}]}"#.into()),
        "subscriptions" => {
            (200, r#"{"items":[{"snippet":{"title":"Artist","resourceId":{"channelId":"UC1"}}}]}"#.into())
        }
        _ => (404, "{}".into()),
    }
}

#[tokio::test]
async fn sync_mirrors_the_whole_library() {
    let api = MockServer::start(library_handler(false)).await;
    let cache = CacheHandle::new(cache());

    let report = sync_library(&client_for(&api), &cache, &CancellationToken::new()).await.unwrap();
    assert_eq!(
        report,
        SyncReport { playlists: 2, tracks: 2, liked: 1, subscriptions: 1, failed: vec![] }
    );

    let (playlists, p1, liked, subs) = cache
        .run(|c| Ok((c.playlists()?, c.playlist_tracks("PL1")?, c.liked()?, c.subscriptions()?)))
        .await
        .unwrap();
    assert_eq!(playlists.len(), 2);
    assert_eq!(p1[0].title, "Song One");
    assert_eq!(liked[0].title, "Liked Song");
    assert_eq!(subs[0].id, "UC1");
}

#[tokio::test]
async fn one_failing_playlist_does_not_lose_the_rest_or_its_old_data() {
    let cache = CacheHandle::new(cache());

    // First, a healthy sync.
    let api = MockServer::start(library_handler(false)).await;
    sync_library(&client_for(&api), &cache, &CancellationToken::new()).await.unwrap();

    // Then PL2 starts failing.
    let api = MockServer::start(library_handler(true)).await;
    let report = sync_library(&client_for(&api), &cache, &CancellationToken::new()).await.unwrap();

    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, "PL2");
    assert_eq!(report.liked, 1);
    let pl2 = cache.run(|c| c.playlist_tracks("PL2")).await.unwrap();
    assert_eq!(pl2[0].title, "Song Two", "stale data beats an empty playlist");
}

#[tokio::test]
async fn quota_exhaustion_aborts_the_sync() {
    let api = MockServer::start(|_| {
        (403, r#"{"error":{"code":403,"message":"q","errors":[{"reason":"quotaExceeded"}]}}"#.into())
    })
    .await;
    let cache = CacheHandle::new(cache());
    let err = sync_library(&client_for(&api), &cache, &CancellationToken::new()).await.unwrap_err();
    assert!(matches!(err, SyncError::Api(ApiError::QuotaExceeded)), "got {err:?}");
}

#[tokio::test]
async fn cancelled_syncs_stop_before_any_request() {
    let api = MockServer::start(library_handler(false)).await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = sync_library(&client_for(&api), &CacheHandle::new(cache()), &cancel).await.unwrap_err();
    assert!(matches!(err, SyncError::Cancelled));
    assert!(api.requests().is_empty());
}

#[tokio::test]
async fn an_account_without_a_channel_still_syncs_its_likes() {
    // What YouTube answers for a Google account that never made a channel:
    // no channel, "channel not found" for playlists and subscriptions, yet the
    // account's likes are reachable with myRating=like.
    let api = MockServer::start(|req| match endpoint(req) {
        "channels" => (200, r#"{"items":[]}"#.into()),
        "playlists" | "subscriptions" => {
            (404, r#"{"error":{"code":404,"message":"Channel not found.","errors":[{"reason":"channelNotFound"}]}}"#.into())
        }
        "videos" => {
            assert_eq!(req.query("myRating").as_deref(), Some("like"));
            (
                200,
                r#"{"items":[
                    {"id":"v1","snippet":{"title":"Avenir","channelTitle":"Rowjay Cob","categoryId":"10",
                                          "thumbnails":{"medium":{"url":"t1"}}},"contentDetails":{"duration":"PT2M46S"}},
                    {"id":"v2","snippet":{"title":"Vlog","channelTitle":"Someone","categoryId":"22"},"contentDetails":{"duration":"PT5M"}}]}"#
                    .into(),
            )
        }
        other => panic!("unexpected request {other}"),
    })
    .await;
    let cache = CacheHandle::new(cache());

    let report = sync_library(&client_for(&api), &cache, &CancellationToken::new()).await.unwrap();
    assert_eq!(report.liked, 2);
    assert_eq!(report.playlists, 0, "no channel, no playlists, and that is not a failure");
    assert!(report.failed.is_empty(), "nor are the missing subscriptions: {:?}", report.failed);

    let (liked, music) = cache.run(|c| Ok((c.liked()?, c.liked_filtered(true)?))).await.unwrap();
    assert_eq!(liked.len(), 2);
    assert_eq!((music.len(), music[0].title.as_str()), (1, "Avenir"), "the Music-only filter still works");
    assert_eq!(liked[0].duration, Some(Duration::from_secs(166)));
}

// ---- when likes were made ---------------------------------------------------

#[test]
fn the_first_sync_dates_every_like_as_old_and_later_syncs_date_new_ones_now() {
    let mut c = cache();
    c.replace_liked(&[track("a", "A", "X"), track("b", "B", "X")]).unwrap();
    let first = c.liked_times().unwrap();
    assert_eq!((first["a"], first["b"]), (0, 0), "nothing is known about the first batch");

    // Later, "n" was liked elsewhere: it is new to us, the others keep their time.
    c.replace_liked(&[track("n", "N", "X"), track("a", "A", "X"), track("b", "B", "X")]).unwrap();
    let later = c.liked_times().unwrap();
    assert!(later["n"] > 1_700_000_000, "dated at about now: {}", later["n"]);
    assert_eq!((later["a"], later["b"]), (0, 0));
}

#[test]
fn a_like_made_in_the_app_is_dated_now_and_keeps_its_time_through_a_sync() {
    let mut c = cache();
    c.replace_liked(&[track("old", "Old", "X")]).unwrap();
    c.add_liked(&track("mine", "Mine", "X")).unwrap();
    let at = c.liked_times().unwrap()["mine"];
    assert!(at > 1_700_000_000);
    c.replace_liked(&[track("mine", "Mine", "X"), track("old", "Old", "X")]).unwrap();
    assert_eq!(c.liked_times().unwrap()["mine"], at);
}

#[test]
fn databases_from_before_like_times_are_upgraded_in_place() {
    let dir = std::env::temp_dir().join(format!("ytmusic-cache-v1-{}", std::process::id()));
    let path = dir.join("library.db");
    std::fs::create_dir_all(&dir).unwrap();
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "INSERT INTO tracks (video_id, title, artist) VALUES ('a', 'Alpha', 'X');
             INSERT INTO liked_tracks (position, video_id) VALUES (0, 'a');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }
    let c = Cache::open(&path).unwrap();
    assert_eq!(c.liked().unwrap()[0].title, "Alpha", "the old like is still there");
    assert_eq!(c.liked_times().unwrap()["a"], 0, "and counts as an old one");
    let _ = std::fs::remove_dir_all(dir);
}
