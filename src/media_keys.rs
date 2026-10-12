//! The keyboard's media keys, and the "now playing" tile in the OS.
//!
//! On Windows this is the System Media Transport Controls (media keys, the
//! volume flyout, the lock screen); on Linux it is MPRIS over D-Bus (media
//! keys, GNOME/KDE panels, `playerctl`). Both work while the window is not
//! focused. Where the OS offers nothing, the app simply runs without it.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection};

/// How far the seek keys on some keyboards and panels jump.
const SEEK_STEP: f32 = 5.0;
/// A position this far from where playback should be counts as a seek.
const SEEK_JUMP: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    /// Move by this many seconds (negative goes back).
    SeekBy(f32),
    /// Jump to this many seconds.
    SeekTo(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Paused,
    Playing,
}

/// Turns an OS event into something the app understands; `None` for events
/// the app has no use for (raise, quit, open-uri, volume).
pub fn translate(event: MediaControlEvent) -> Option<MediaCommand> {
    let sign = |direction| if direction == SeekDirection::Forward { 1.0 } else { -1.0 };
    Some(match event {
        MediaControlEvent::Play => MediaCommand::Play,
        MediaControlEvent::Pause => MediaCommand::Pause,
        MediaControlEvent::Toggle => MediaCommand::Toggle,
        MediaControlEvent::Next => MediaCommand::Next,
        MediaControlEvent::Previous => MediaCommand::Previous,
        MediaControlEvent::Stop => MediaCommand::Stop,
        MediaControlEvent::Seek(direction) => MediaCommand::SeekBy(sign(direction) * SEEK_STEP),
        MediaControlEvent::SeekBy(direction, by) => MediaCommand::SeekBy(sign(direction) * by.as_secs_f32()),
        MediaControlEvent::SetPosition(MediaPosition(at)) => MediaCommand::SeekTo(at.as_secs_f32()),
        _ => return None,
    })
}

/// What has to be told to the OS after a change, so it is not repeated every frame.
#[derive(Default)]
struct Sync {
    track: Option<String>,
    state: Option<PlayState>,
    /// Where playback was when the OS was last told, and when.
    told: Option<(Duration, Instant)>,
}

#[derive(Debug, PartialEq, Eq)]
struct Plan {
    metadata: bool,
    playback: bool,
}

impl Sync {
    fn plan(&mut self, now: Instant, track: Option<&str>, state: PlayState, position: Duration) -> Plan {
        let metadata = self.track.as_deref() != track;
        if metadata {
            self.track = track.map(str::to_owned);
        }
        // Playing time is extrapolated by the OS, so only a different state,
        // a new song or a seek has to be reported.
        let moved = self.told.is_none_or(|(at, when)| {
            let expected = if self.state == Some(PlayState::Playing) { at + now.duration_since(when) } else { at };
            position.abs_diff(expected) > SEEK_JUMP
        });
        let playback = metadata || self.state != Some(state) || moved;
        if playback {
            self.state = Some(state);
            self.told = Some((position, now));
        }
        Plan { metadata, playback }
    }
}

pub struct MediaKeys {
    controls: Option<MediaControls>,
    rx: Receiver<MediaCommand>,
    error: Option<String>,
    sync: Sync,
}

impl MediaKeys {
    /// `hwnd` is the window handle, which Windows needs and other systems ignore.
    pub fn new(ctx: egui::Context, hwnd: Option<*mut std::ffi::c_void>) -> Self {
        let (tx, rx) = mpsc::channel();
        let config = PlatformConfig { display_name: "Sleepy Player", dbus_name: "sleepy_player", hwnd };
        let mut error = None;
        let controls = MediaControls::new(config)
            .and_then(|mut controls| {
                controls.attach(move |event| {
                    if let Some(command) = translate(event) {
                        let _ = tx.send(command);
                        ctx.request_repaint();
                    }
                })?;
                Ok(controls)
            })
            .map_err(|e| error = Some(format!("{e:?}")))
            .ok();
        Self { controls, rx, error, sync: Sync::default() }
    }

    /// Why the media keys are unavailable, if they are.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn poll(&self) -> Vec<MediaCommand> {
        self.rx.try_iter().collect()
    }

    /// Keeps the OS tile in step with what is playing.
    pub fn update(&mut self, track: Option<&crate::ytdlp::Track>, state: PlayState, position: Duration) {
        let Some(controls) = &mut self.controls else { return };
        let plan = self.sync.plan(Instant::now(), track.map(|t| t.id.as_str()), state, position);
        if plan.metadata {
            let cover = track.map(|t| match &t.thumbnail {
                Some(url) => url.clone(),
                None => format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", t.id),
            });
            let _ = controls.set_metadata(MediaMetadata {
                title: track.map(|t| t.title.as_str()),
                artist: track.map(|t| t.channel.as_str()),
                album: None,
                cover_url: cover.as_deref(),
                duration: track.and_then(|t| t.duration),
            });
        }
        if plan.playback {
            let progress = Some(MediaPosition(position));
            let _ = controls.set_playback(match state {
                PlayState::Stopped => MediaPlayback::Stopped,
                PlayState::Paused => MediaPlayback::Paused { progress },
                PlayState::Playing => MediaPlayback::Playing { progress },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_keys_map_to_commands() {
        assert_eq!(translate(MediaControlEvent::Toggle), Some(MediaCommand::Toggle));
        assert_eq!(translate(MediaControlEvent::Next), Some(MediaCommand::Next));
        assert_eq!(translate(MediaControlEvent::Previous), Some(MediaCommand::Previous));
        assert_eq!(translate(MediaControlEvent::Stop), Some(MediaCommand::Stop));
        assert_eq!(translate(MediaControlEvent::Play), Some(MediaCommand::Play));
        assert_eq!(translate(MediaControlEvent::Pause), Some(MediaCommand::Pause));
    }

    #[test]
    fn seeking_events_carry_direction_and_amount() {
        let by = |d, secs| translate(MediaControlEvent::SeekBy(d, Duration::from_secs(secs)));
        assert_eq!(by(SeekDirection::Forward, 10), Some(MediaCommand::SeekBy(10.0)));
        assert_eq!(by(SeekDirection::Backward, 10), Some(MediaCommand::SeekBy(-10.0)));
        assert_eq!(translate(MediaControlEvent::Seek(SeekDirection::Backward)), Some(MediaCommand::SeekBy(-SEEK_STEP)));
        let to = translate(MediaControlEvent::SetPosition(MediaPosition(Duration::from_secs(42))));
        assert_eq!(to, Some(MediaCommand::SeekTo(42.0)));
    }

    #[test]
    fn events_the_app_does_not_use_are_dropped() {
        assert_eq!(translate(MediaControlEvent::Raise), None);
        assert_eq!(translate(MediaControlEvent::Quit), None);
        assert_eq!(translate(MediaControlEvent::SetVolume(0.5)), None);
    }

    #[test]
    fn the_os_is_told_only_what_changed() {
        let mut sync = Sync::default();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let secs = Duration::from_secs;

        assert_eq!(sync.plan(at(0), Some("a"), PlayState::Playing, secs(0)), Plan { metadata: true, playback: true });
        // Playing on as expected: nothing to say.
        assert_eq!(sync.plan(at(1), Some("a"), PlayState::Playing, secs(1)), Plan { metadata: false, playback: false });
        assert_eq!(sync.plan(at(30), Some("a"), PlayState::Playing, secs(30)), Plan { metadata: false, playback: false });
        // A seek.
        assert_eq!(sync.plan(at(31), Some("a"), PlayState::Playing, secs(100)), Plan { metadata: false, playback: true });
        // Pausing, then a new song.
        assert_eq!(sync.plan(at(32), Some("a"), PlayState::Paused, secs(101)), Plan { metadata: false, playback: true });
        assert_eq!(sync.plan(at(60), Some("a"), PlayState::Paused, secs(101)), Plan { metadata: false, playback: false });
        assert_eq!(sync.plan(at(61), Some("b"), PlayState::Playing, secs(0)), Plan { metadata: true, playback: true });
        // Nothing playing.
        assert_eq!(sync.plan(at(70), None, PlayState::Stopped, secs(0)), Plan { metadata: true, playback: true });
    }
}
