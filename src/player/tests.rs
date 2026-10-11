use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;

#[derive(Default)]
struct MockState {
    loads: Vec<String>,
    prefetches: Vec<String>,
    seeks: Vec<Duration>,
    paused: bool,
    stopped: bool,
    volume: f32,
    position: Duration,
    duration: Option<Duration>,
    finished: bool,
    fail: HashSet<String>,
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<MockState>>);

impl Shared {
    fn with<R>(&self, f: impl FnOnce(&mut MockState) -> R) -> R {
        f(&mut self.0.lock().unwrap())
    }
}

struct MockBackend(Shared);

impl PlaybackBackend for MockBackend {
    fn load(&mut self, track: &Track) -> Result<(), PlayerError> {
        self.0.with(|s| {
            if s.fail.contains(&track.video_id) {
                return Err(PlayerError::Backend("boom".into()));
            }
            s.loads.push(track.video_id.clone());
            s.position = Duration::ZERO;
            s.finished = false;
            s.paused = false;
            s.stopped = false;
            Ok(())
        })
    }

    fn prefetch(&mut self, track: &Track) {
        self.0.with(|s| s.prefetches.push(track.video_id.clone()));
    }

    fn pause(&mut self) {
        self.0.with(|s| s.paused = true);
    }

    fn resume(&mut self) {
        self.0.with(|s| s.paused = false);
    }

    fn stop(&mut self) {
        self.0.with(|s| s.stopped = true);
    }

    fn seek(&mut self, position: Duration) {
        self.0.with(|s| {
            s.seeks.push(position);
            s.position = position;
        });
    }

    fn set_volume(&mut self, volume: f32) {
        self.0.with(|s| s.volume = volume);
    }

    fn status(&self) -> BackendStatus {
        self.0.with(|s| BackendStatus { position: s.position, duration: s.duration, finished: s.finished })
    }
}

fn track(id: &str) -> Track {
    Track {
        video_id: id.into(),
        title: id.to_uppercase(),
        artist: "artist".into(),
        duration: None,
        thumbnail_url: None,
        category_id: None,
    }
}

fn tracks(ids: &[&str]) -> Vec<Track> {
    ids.iter().map(|id| track(id)).collect()
}

struct Harness {
    player: Player,
    mock: Shared,
    cancel: CancellationToken,
}

fn start() -> Harness {
    let mock = Shared::default();
    let cancel = CancellationToken::new();
    let config = PlayerConfig { tick: Duration::from_millis(5), ..PlayerConfig::default() };
    let backend = MockBackend(mock.clone());
    let player = spawn(move || Ok(backend), config, cancel.clone());
    Harness { player, mock, cancel }
}

impl Harness {
    fn send(&self, command: Command) {
        self.player.handle.send(command).unwrap();
    }

    /// Next event satisfying `pred`; other events are skipped.
    async fn wait(&mut self, pred: impl Fn(&Event) -> bool) -> Event {
        let wait = async {
            loop {
                let event = self.player.events.recv().await.expect("player stopped unexpectedly");
                if pred(&event) {
                    return event;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(3), wait).await.expect("timed out waiting for event")
    }

    async fn wait_track(&mut self, id: &str) {
        let id = id.to_owned();
        self.wait(move |e| matches!(e, Event::TrackChanged(Some(t)) if t.video_id == id)).await;
    }

    async fn wait_state(&mut self, state: PlaybackState) {
        self.wait(move |e| *e == Event::State(state)).await;
    }
}

async fn eventually(mut cond: impl FnMut() -> bool) {
    for _ in 0..600 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("condition not met in time");
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(80)).await;
}

#[tokio::test]
async fn play_loads_the_first_track() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a", "b", "c"]), start: 0 });
    h.wait_track("a").await;
    h.wait_state(PlaybackState::Playing).await;
    assert_eq!(h.mock.with(|s| s.loads.clone()), ["a"]);
}

#[tokio::test]
async fn next_track_is_prefetched_once_at_eighty_percent() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 0 });
    h.wait_track("a").await;
    h.mock.with(|s| s.duration = Some(Duration::from_secs(100)));

    h.mock.with(|s| s.position = Duration::from_secs(79));
    settle().await;
    assert!(h.mock.with(|s| s.prefetches.is_empty()), "too early at 79 %");

    h.mock.with(|s| s.position = Duration::from_secs(81));
    let event = h.wait(|e| matches!(e, Event::Prefetching(_))).await;
    assert!(matches!(event, Event::Prefetching(t) if t.video_id == "b"));

    settle().await; // many more ticks at 81 %
    assert_eq!(h.mock.with(|s| s.prefetches.clone()), ["b"]);
}

#[tokio::test]
async fn prefetch_uses_catalog_duration_when_the_backend_does_not_know_it() {
    let mut h = start();
    let mut a = track("a");
    a.duration = Some(Duration::from_secs(200));
    h.send(Command::Play { tracks: vec![a, track("b")], start: 0 });
    h.wait_track("a").await;

    h.mock.with(|s| s.position = Duration::from_secs(161)); // > 80 % of 200 s
    h.wait(|e| matches!(e, Event::Prefetching(_))).await;
}

#[tokio::test]
async fn finishing_a_track_starts_the_next_one() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 0 });
    h.wait_track("a").await;

    h.mock.with(|s| s.finished = true);
    h.wait_track("b").await;
    assert_eq!(h.mock.with(|s| s.loads.clone()), ["a", "b"]);
}

#[tokio::test]
async fn running_out_of_tracks_stops_playback() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a"]), start: 0 });
    h.wait_state(PlaybackState::Playing).await;

    h.mock.with(|s| s.finished = true);
    h.wait(|e| matches!(e, Event::TrackChanged(None))).await;
    h.wait_state(PlaybackState::Stopped).await;
    assert!(h.mock.with(|s| s.stopped));
}

#[tokio::test]
async fn pause_resume_and_toggle_drive_the_backend() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a"]), start: 0 });
    h.wait_state(PlaybackState::Playing).await;

    h.send(Command::Pause);
    h.wait_state(PlaybackState::Paused).await;
    assert!(h.mock.with(|s| s.paused));

    h.send(Command::Toggle);
    h.wait_state(PlaybackState::Playing).await;
    assert!(!h.mock.with(|s| s.paused));

    h.send(Command::Toggle);
    h.wait_state(PlaybackState::Paused).await;
}

#[tokio::test]
async fn paused_playback_neither_advances_nor_prefetches() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 0 });
    h.wait_state(PlaybackState::Playing).await;
    h.send(Command::Pause);
    h.wait_state(PlaybackState::Paused).await;

    h.mock.with(|s| {
        s.duration = Some(Duration::from_secs(10));
        s.position = Duration::from_secs(9);
        s.finished = true;
    });
    settle().await;
    assert_eq!(h.mock.with(|s| (s.loads.len(), s.prefetches.len())), (1, 0));
}

#[tokio::test]
async fn previous_goes_back_early_and_restarts_late() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 1 });
    h.wait_track("b").await;

    h.mock.with(|s| s.position = Duration::from_secs(1));
    h.send(Command::Previous);
    h.wait_track("a").await;

    h.send(Command::Next);
    h.wait_track("b").await;

    h.mock.with(|s| s.position = Duration::from_secs(10));
    h.send(Command::Previous);
    eventually(|| h.mock.with(|s| s.seeks == [Duration::ZERO])).await;
    assert_eq!(h.mock.with(|s| s.loads.clone()), ["b", "a", "b"], "restarted in place");
}

#[tokio::test]
async fn next_on_the_last_track_ends_the_queue() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a"]), start: 0 });
    h.wait_state(PlaybackState::Playing).await;
    h.send(Command::Next);
    h.wait(|e| matches!(e, Event::TrackChanged(None))).await;
}

#[tokio::test]
async fn unplayable_tracks_are_reported_and_skipped() {
    let mut h = start();
    h.mock.with(|s| s.fail.insert("b".into()));
    h.send(Command::Play { tracks: tracks(&["b", "c"]), start: 0 });

    let error = h.wait(|e| matches!(e, Event::Error(_))).await;
    assert!(matches!(error, Event::Error(m) if m.contains("\"B\"")));
    h.wait_track("c").await;
}

#[tokio::test]
async fn a_queue_of_only_unplayable_tracks_stops_instead_of_looping() {
    let mut h = start();
    h.mock.with(|s| {
        s.fail.insert("a".into());
        s.fail.insert("b".into());
    });
    h.send(Command::SetRepeat(RepeatMode::All)); // would loop forever if unguarded
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 0 });

    h.wait(|e| matches!(e, Event::TrackChanged(None))).await;
    assert!(h.mock.with(|s| s.loads.is_empty()));
}

#[tokio::test]
async fn repeat_one_replays_the_track_and_never_prefetches() {
    let mut h = start();
    h.send(Command::SetRepeat(RepeatMode::One));
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 0 });
    h.wait_track("a").await;

    h.mock.with(|s| {
        s.duration = Some(Duration::from_secs(100));
        s.position = Duration::from_secs(95);
    });
    settle().await;
    assert!(h.mock.with(|s| s.prefetches.is_empty()));

    h.mock.with(|s| s.finished = true);
    h.wait_track("a").await;
    assert_eq!(h.mock.with(|s| s.loads.clone()), ["a", "a"]);
}

#[tokio::test]
async fn repeat_all_wraps_to_the_first_track() {
    let mut h = start();
    h.send(Command::SetRepeat(RepeatMode::All));
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 1 });
    h.wait_track("b").await;

    h.mock.with(|s| s.finished = true);
    h.wait_track("a").await;
}

#[tokio::test]
async fn queued_tracks_are_announced_and_ordered() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 0 });
    h.wait_track("a").await;

    h.send(Command::Enqueue(track("z")));
    let event = h.wait(|e| matches!(e, Event::QueueChanged { len: 3, .. })).await;
    assert_eq!(event, Event::QueueChanged { len: 3, current: Some(0) });

    h.send(Command::PlayNext(track("x"))); // a, x, b, z
    h.wait(|e| matches!(e, Event::QueueChanged { len: 4, .. })).await;
    h.send(Command::Next);
    h.wait_track("x").await;
}

#[tokio::test]
async fn volume_is_clamped_and_survives_track_changes() {
    let mut h = start();
    h.send(Command::SetVolume(7.0));
    eventually(|| h.mock.with(|s| s.volume == 1.0)).await;

    h.send(Command::SetVolume(f32::NAN)); // ignored
    h.send(Command::SetVolume(0.3));
    h.send(Command::Play { tracks: tracks(&["a", "b"]), start: 0 });
    h.wait_track("a").await;
    h.mock.with(|s| s.volume = 1.0); // a backend that resets volume on load
    h.send(Command::Next);
    h.wait_track("b").await;
    assert_eq!(h.mock.with(|s| s.volume), 0.3);
}

#[tokio::test]
async fn seeking_a_stopped_player_does_nothing() {
    let h = start();
    h.send(Command::Seek(Duration::from_secs(30)));
    settle().await;
    assert!(h.mock.with(|s| s.seeks.is_empty()));
}

#[tokio::test]
async fn cancelling_stops_the_backend_and_closes_the_event_stream() {
    let mut h = start();
    h.send(Command::Play { tracks: tracks(&["a"]), start: 0 });
    h.wait_state(PlaybackState::Playing).await;

    h.cancel.cancel();
    let closed = async { while h.player.events.recv().await.is_some() {} };
    tokio::time::timeout(Duration::from_secs(3), closed).await.expect("event stream never closed");
    assert!(h.mock.with(|s| s.stopped));
    h.player.thread.join().unwrap();
    assert!(matches!(h.player.handle.send(Command::Pause), Err(PlayerError::Closed)));
}

#[tokio::test]
async fn dropping_every_handle_ends_the_worker() {
    let Harness { player, mock, .. } = start();
    let Player { handle, mut events, thread } = player;
    drop(handle);

    let closed = async { while events.recv().await.is_some() {} };
    tokio::time::timeout(Duration::from_secs(3), closed).await.expect("worker kept running");
    thread.join().unwrap();
    assert!(mock.with(|s| s.stopped));
}

#[tokio::test]
async fn a_backend_that_fails_to_start_is_reported() {
    let cancel = CancellationToken::new();
    let mut player = spawn::<MockBackend, _>(
        || Err(PlayerError::Backend("no audio device".into())),
        PlayerConfig::default(),
        cancel,
    );
    let event = tokio::time::timeout(Duration::from_secs(3), player.events.recv()).await.unwrap();
    assert!(matches!(event, Some(Event::Error(m)) if m.contains("no audio device")));
}
