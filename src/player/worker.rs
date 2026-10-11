//! The loop that owns the backend, the queue and the prefetch trigger.

use std::time::Duration;

use tokio::sync::mpsc::{Receiver, Sender, error::TrySendError};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::prefetch::PrefetchTrigger;
use super::queue::Queue;
use super::{Command, Event, PlaybackBackend, PlaybackState, PlayerConfig};

pub(super) async fn run<B: PlaybackBackend>(
    backend: B,
    mut commands: Receiver<Command>,
    events: Sender<Event>,
    config: PlayerConfig,
    cancel: CancellationToken,
) {
    let mut ticker = tokio::time::interval(config.tick);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut worker = Worker {
        backend,
        events,
        queue: Queue::new(),
        trigger: PrefetchTrigger::new(config.prefetch_threshold),
        state: PlaybackState::Stopped,
        volume: 1.0,
        restart_threshold: config.restart_threshold,
    };

    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            command = commands.recv() => match command {
                Some(command) => worker.handle(command).await,
                // Every handle was dropped: nobody can control us any more.
                None => break,
            },
            _ = ticker.tick() => worker.tick().await,
        }
    }
    worker.backend.stop();
}

struct Worker<B> {
    backend: B,
    events: Sender<Event>,
    queue: Queue,
    trigger: PrefetchTrigger,
    state: PlaybackState,
    volume: f32,
    restart_threshold: Duration,
}

impl<B: PlaybackBackend> Worker<B> {
    async fn emit(&self, event: Event) {
        // A closed channel means the UI is gone; the cancel token ends us.
        let _ = self.events.send(event).await;
    }

    /// Progress is best-effort: if the UI lags, drop it rather than stall.
    fn emit_progress(&self, position: Duration, duration: Option<Duration>) {
        match self.events.try_send(Event::Progress { position, duration }) {
            Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Closed(_)) => {}
        }
    }

    async fn emit_queue(&self) {
        self.emit(Event::QueueChanged { len: self.queue.len(), current: self.queue.current_index() }).await;
    }

    async fn set_state(&mut self, state: PlaybackState) {
        if self.state != state {
            self.state = state;
            self.emit(Event::State(state)).await;
        }
    }

    async fn handle(&mut self, command: Command) {
        match command {
            Command::Play { tracks, start } => {
                self.queue.set(tracks, start);
                self.emit_queue().await;
                self.play_current().await;
            }
            Command::Enqueue(track) => {
                self.queue.enqueue(track);
                self.emit_queue().await;
            }
            Command::PlayNext(track) => {
                self.queue.play_next(track);
                self.emit_queue().await;
            }
            Command::Pause => {
                if self.state == PlaybackState::Playing {
                    self.backend.pause();
                    self.set_state(PlaybackState::Paused).await;
                }
            }
            Command::Resume => match self.state {
                PlaybackState::Paused => {
                    self.backend.resume();
                    self.set_state(PlaybackState::Playing).await;
                }
                // Restart the current track after a stop, if there is one.
                PlaybackState::Stopped if self.queue.current().is_some() => self.play_current().await,
                _ => {}
            },
            Command::Toggle => {
                let next = if self.state == PlaybackState::Playing { Command::Pause } else { Command::Resume };
                Box::pin(self.handle(next)).await;
            }
            Command::Next => {
                if self.queue.skip_next().is_some() {
                    self.play_current().await;
                } else {
                    self.finish_queue().await;
                }
            }
            Command::Previous => {
                if self.state == PlaybackState::Stopped && self.queue.current().is_none() {
                    return;
                }
                if self.backend.status().position > self.restart_threshold {
                    self.backend.seek(Duration::ZERO);
                    self.emit_progress(Duration::ZERO, self.backend.status().duration);
                } else if self.queue.skip_previous().is_some() {
                    self.play_current().await;
                }
            }
            Command::Seek(position) => {
                if self.state != PlaybackState::Stopped {
                    self.backend.seek(position);
                    let status = self.backend.status();
                    self.emit_progress(status.position, status.duration);
                }
            }
            Command::SetVolume(volume) => {
                self.volume = if volume.is_nan() { self.volume } else { volume.clamp(0.0, 1.0) };
                self.backend.set_volume(self.volume);
            }
            Command::SetRepeat(mode) => self.queue.set_repeat(mode),
            Command::Stop => {
                self.backend.stop();
                self.set_state(PlaybackState::Stopped).await;
            }
        }
    }

    /// Loads the queue's current track. A track that fails to load is
    /// reported and skipped; once every track has failed in a row, playback
    /// stops instead of spinning.
    async fn play_current(&mut self) {
        let mut failures = 0;
        loop {
            let Some(track) = self.queue.current().cloned() else {
                self.finish_queue().await;
                return;
            };

            match self.backend.load(&track) {
                Ok(()) => {
                    self.backend.set_volume(self.volume);
                    self.trigger.reset();
                    self.emit(Event::TrackChanged(Some(track))).await;
                    self.emit_queue().await;
                    // Always announce Playing: a skip while paused resumes playback.
                    self.state = PlaybackState::Playing;
                    self.emit(Event::State(PlaybackState::Playing)).await;
                    return;
                }
                Err(error) => {
                    self.emit(Event::Error(format!("cannot play \"{}\": {error}", track.title))).await;
                    failures += 1;
                    if failures >= self.queue.len() || self.queue.skip_next().is_none() {
                        self.finish_queue().await;
                        return;
                    }
                }
            }
        }
    }

    async fn finish_queue(&mut self) {
        self.backend.stop();
        self.emit(Event::TrackChanged(None)).await;
        self.emit_queue().await;
        self.set_state(PlaybackState::Stopped).await;
    }

    async fn tick(&mut self) {
        if self.state != PlaybackState::Playing {
            return;
        }
        let status = self.backend.status();

        if status.finished {
            if self.queue.advance().is_some() {
                self.play_current().await;
            } else {
                self.finish_queue().await;
            }
            return;
        }

        self.emit_progress(status.position, status.duration);

        let Some(current) = self.queue.current() else {
            return;
        };
        // Backends may not know the length yet; fall back to catalog metadata.
        let duration = status.duration.or(current.duration);
        let next = self.queue.peek_next();
        if self.trigger.should_prefetch(current, next, status.position, duration)
            && let Some(next) = next.cloned()
        {
            self.backend.prefetch(&next);
            self.emit(Event::Prefetching(next)).await;
        }
    }
}
