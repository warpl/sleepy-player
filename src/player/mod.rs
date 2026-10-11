//! Playback control: a queue, a prefetch policy and an async worker.
//!
//! The worker owns a [`PlaybackBackend`] and is driven entirely through
//! channels, so a UI or CLI never blocks on audio:
//!
//! ```text
//!  UI / CLI ──Command──▶ mpsc ──▶ worker thread ──▶ PlaybackBackend
//!     ▲                              │ (queue, 250 ms tick, 80 % prefetch)
//!     └────────Event◀──── mpsc ◀─────┘
//! ```
//!
//! What this module deliberately does **not** do is decide where audio comes
//! from. A backend turns a [`Track`] into sound; that is the single place
//! where a decoder, an embedded official player or any other source plugs in.
//!
//! ## Prefetch contract
//! When the current track passes 80 % of its length the worker calls
//! [`PlaybackBackend::prefetch`] once for the track that follows. A backend
//! should use that to buffer or decode ahead without disturbing playback, so
//! the later [`PlaybackBackend::load`] of that track starts without a gap.
//! Truly sample-accurate gapless output additionally needs the backend to
//! append the prefetched source to its output before the current one ends.

mod prefetch;
mod queue;
mod worker;

use std::time::Duration;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::models::Track;

pub use prefetch::{DEFAULT_THRESHOLD, PrefetchTrigger};
pub use queue::{Queue, RepeatMode};

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("playback backend error: {0}")]
    Backend(String),
    #[error("the player is not running")]
    Closed,
    #[error("the player is busy; command dropped")]
    Busy,
}

/// What the backend reports about the loaded track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackendStatus {
    pub position: Duration,
    pub duration: Option<Duration>,
    /// The loaded track played to its end.
    pub finished: bool,
}

/// Turns tracks into sound. Called only from the worker thread, so it does
/// not need to be `Send` and may hold OS audio handles.
pub trait PlaybackBackend {
    /// Stop whatever plays and start `track` from the beginning.
    fn load(&mut self, track: &Track) -> Result<(), PlayerError>;

    /// Prepare `track` so a following `load` is instant. Must return quickly
    /// (start background work) and must not interrupt current playback.
    fn prefetch(&mut self, track: &Track);

    fn pause(&mut self);
    fn resume(&mut self);
    fn stop(&mut self);
    fn seek(&mut self, position: Duration);
    /// `0.0` (silent) to `1.0` (full).
    fn set_volume(&mut self, volume: f32);
    fn status(&self) -> BackendStatus;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Replace the queue and start playing at `start`.
    Play { tracks: Vec<Track>, start: usize },
    Enqueue(Track),
    PlayNext(Track),
    Pause,
    Resume,
    Toggle,
    Next,
    Previous,
    Seek(Duration),
    SetVolume(f32),
    SetRepeat(RepeatMode),
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    State(PlaybackState),
    /// `None` when the queue ran out.
    TrackChanged(Option<Track>),
    Progress { position: Duration, duration: Option<Duration> },
    QueueChanged { len: usize, current: Option<usize> },
    /// The next track is being prepared (see the prefetch contract above).
    Prefetching(Track),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct PlayerConfig {
    /// How often progress is polled and prefetching is evaluated.
    pub tick: Duration,
    /// Fraction of the track after which the next one is prefetched.
    pub prefetch_threshold: f32,
    /// "Previous" restarts the track when it has played longer than this.
    pub restart_threshold: Duration,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(250),
            prefetch_threshold: DEFAULT_THRESHOLD,
            restart_threshold: Duration::from_secs(3),
        }
    }
}

/// Cheap, cloneable sender for commands. Usable from sync code (an egui
/// frame) and async code alike.
#[derive(Debug, Clone)]
pub struct PlayerHandle {
    commands: mpsc::Sender<Command>,
}

impl PlayerHandle {
    /// Non-blocking send. Fails with [`PlayerError::Busy`] when the worker is
    /// far behind, instead of freezing the caller.
    pub fn send(&self, command: Command) -> Result<(), PlayerError> {
        self.commands.try_send(command).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => PlayerError::Busy,
            mpsc::error::TrySendError::Closed(_) => PlayerError::Closed,
        })
    }

    /// Waits for room in the queue; for async callers that must not drop commands.
    pub async fn send_async(&self, command: Command) -> Result<(), PlayerError> {
        self.commands.send(command).await.map_err(|_| PlayerError::Closed)
    }
}

pub struct Player {
    pub handle: PlayerHandle,
    pub events: mpsc::Receiver<Event>,
    /// Joined after `cancel` fires to be sure the backend has been dropped.
    pub thread: std::thread::JoinHandle<()>,
}

const COMMAND_BUFFER: usize = 64;
const EVENT_BUFFER: usize = 256;

/// Starts the worker on its own thread. `make_backend` runs *on that thread*,
/// so backends holding non-`Send` audio handles are fine. Cancelling `cancel`
/// stops playback and ends the thread.
pub fn spawn<B, F>(make_backend: F, config: PlayerConfig, cancel: CancellationToken) -> Player
where
    B: PlaybackBackend + 'static,
    F: FnOnce() -> Result<B, PlayerError> + Send + 'static,
{
    let (command_tx, command_rx) = mpsc::channel(COMMAND_BUFFER);
    let (event_tx, event_rx) = mpsc::channel(EVENT_BUFFER);

    let thread = std::thread::Builder::new()
        .name("player".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_time().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = event_tx.try_send(Event::Error(format!("cannot start player runtime: {e}")));
                    return;
                }
            };
            runtime.block_on(async move {
                match make_backend() {
                    Ok(backend) => worker::run(backend, command_rx, event_tx, config, cancel).await,
                    Err(e) => {
                        let _ = event_tx.send(Event::Error(e.to_string())).await;
                    }
                }
            });
        })
        .expect("spawning the player thread");

    Player { handle: PlayerHandle { commands: command_tx }, events: event_rx, thread }
}

#[cfg(test)]
mod tests;
