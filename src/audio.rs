//! Local playback on top of rodio. The decoder reads a file that yt-dlp has
//! already cached, so seeking, pausing and duration reporting are exact.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};

pub struct Audio {
    // Must stay alive for as long as anything plays.
    sink: MixerDeviceSink,
    player: Option<Player>,
    duration: Option<Duration>,
}

impl Audio {
    pub fn new() -> Result<Self, String> {
        let sink = DeviceSinkBuilder::open_default_sink()
            .map_err(|e| format!("no audio output device: {e}"))?;
        Ok(Self { sink, player: None, duration: None })
    }

    /// Replaces whatever is playing with the file at `path` and starts it.
    pub fn load(&mut self, path: &Path) -> Result<(), String> {
        let file = File::open(path).map_err(|e| format!("cannot open audio file: {e}"))?;
        let decoder = Decoder::try_from(file).map_err(|e| format!("cannot decode audio: {e}"))?;

        self.duration = decoder.total_duration();
        let player = Player::connect_new(self.sink.mixer());
        player.append(decoder);
        self.player = Some(player);
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
        self.duration = None;
    }

    pub fn is_loaded(&self) -> bool {
        self.player.is_some()
    }

    /// True once the loaded track has played to its end.
    pub fn finished(&self) -> bool {
        self.player.as_ref().is_none_or(|p| p.empty())
    }

    pub fn is_paused(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.is_paused())
    }

    pub fn toggle_pause(&mut self) {
        if let Some(player) = &self.player {
            if player.is_paused() {
                player.play();
            } else {
                player.pause();
            }
        }
    }

    pub fn position(&self) -> Duration {
        self.player.as_ref().map(|p| p.get_pos()).unwrap_or_default()
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn seek(&mut self, pos: Duration) {
        if let Some(player) = &self.player {
            // Seeking is unsupported for some sources; the slider just snaps back.
            let _ = player.try_seek(pos);
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        if let Some(player) = &self.player {
            player.set_volume(volume);
        }
    }
}
