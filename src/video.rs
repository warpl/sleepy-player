//! Showing a song's video.
//!
//! The audio stays the master clock. When the video window is open, yt-dlp
//! saves the picture-only stream at the chosen quality, `ffmpeg` decodes it
//! to raw frames on a worker thread, and each frame is shown when the audio
//! position reaches its timestamp. Nothing is downloaded while the window is
//! closed.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::ytdlp::{self, VideoFormat};

/// Frames with a longer side than this are scaled down while decoding; the
/// window is never bigger on a typical screen, and it keeps the pipe light.
const MAX_DECODE_SIDE: u32 = 1280;
const MAX_FPS: f32 = 30.0;
/// What "Auto" picks when available: sharp, without a huge download.
const AUTO_HEIGHT: u32 = 720;
/// Decoded frames waiting for their time. The decoder pauses when full.
const BUFFERED_FRAMES: usize = 6;
/// Most frames skipped in one go when catching up.
const MAX_CATCH_UP: usize = 120;

/// The height to download for a requested `cap` (0 for auto): the largest
/// available height not above it, or the smallest one if all are above.
pub fn pick_height(available: &[u32], cap: u32) -> Option<u32> {
    let cap = if cap == 0 { AUTO_HEIGHT } else { cap };
    available
        .iter()
        .copied()
        .filter(|h| *h <= cap)
        .max()
        .or_else(|| available.iter().copied().min())
}

/// Output size for a format: its own shape, shrunk until neither side is
/// over the cap, with even numbers because the video codecs need them.
pub fn size_for(format: &VideoFormat) -> (u32, u32) {
    let (w, h) = (format.width.max(2) as f32, format.height.max(2) as f32);
    let scale = (MAX_DECODE_SIDE as f32 / w).min(MAX_DECODE_SIDE as f32 / h).min(1.0);
    let even = |v: f32| ((v * scale).round() as u32 & !1).max(2);
    (even(w), even(h))
}

pub struct Frame {
    pub pts: Duration,
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

enum Item {
    Frame(Frame),
    /// The decoder finished; carries what ffmpeg complained about, if anything.
    End(Option<String>),
}

fn ffmpeg_bin() -> String {
    std::env::var("FFMPEG").unwrap_or_else(|_| "ffmpeg".to_owned())
}

/// Decodes a video file to frames on a worker thread, starting at `start`.
/// Dropping it stops ffmpeg.
pub struct Decoder {
    rx: Receiver<Item>,
    pending: Option<Frame>,
    ended: Option<Option<String>>,
}

impl Decoder {
    pub fn start(path: &Path, start: Duration, size: (u32, u32), fps: f32) -> Result<Self, String> {
        let fps = fps.clamp(1.0, MAX_FPS);
        let mut command = Command::new(ffmpeg_bin());
        command
            .env("PATH", ytdlp::tool_path())
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(["-ss", &format!("{:.3}", start.as_secs_f64())])
            .arg("-i")
            .arg(path)
            .args(["-an", "-sn"])
            .args(["-vf", &format!("fps={fps:.3},scale={}:{}", size.0, size.1)])
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                "ffmpeg was not found. Install it and put it on PATH to watch videos (https://ffmpeg.org).".to_owned()
            }
            _ => format!("failed to start ffmpeg: {e}"),
        })?;

        let mut stdout = child.stdout.take().ok_or("no ffmpeg output")?;
        let mut stderr = child.stderr.take().ok_or("no ffmpeg output")?;
        let (tx, rx) = mpsc::sync_channel(BUFFERED_FRAMES);
        let (w, h) = (size.0 as usize, size.1 as usize);

        std::thread::Builder::new()
            .name("video-decoder".into())
            .spawn(move || read_frames(&mut child, &mut stdout, &mut stderr, &tx, start, fps, [w, h]))
            .map_err(|e| format!("cannot start the video decoder: {e}"))?;
        Ok(Self { rx, pending: None, ended: None })
    }

    /// The newest frame whose time has come, if any. Frames that are already
    /// late are skipped so the picture catches up with the audio.
    pub fn frame_for(&mut self, now: Duration) -> Option<Frame> {
        let mut latest = None;
        for _ in 0..MAX_CATCH_UP {
            let item = match self.pending.take() {
                Some(frame) => Item::Frame(frame),
                None => match self.rx.try_recv() {
                    Ok(item) => item,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.ended.get_or_insert(None);
                        break;
                    }
                },
            };
            match item {
                Item::Frame(frame) if frame.pts <= now => latest = Some(frame),
                Item::Frame(frame) => {
                    self.pending = Some(frame);
                    break;
                }
                Item::End(error) => {
                    self.ended = Some(error);
                    break;
                }
            }
        }
        latest
    }

    /// `Some` once the decoder has run out of frames; holds ffmpeg's complaint.
    pub fn ended(&self) -> Option<&Option<String>> {
        self.ended.as_ref()
    }
}

fn read_frames(
    child: &mut std::process::Child,
    stdout: &mut impl Read,
    stderr: &mut impl Read,
    tx: &SyncSender<Item>,
    start: Duration,
    fps: f32,
    size: [usize; 2],
) {
    let bytes = size[0] * size[1] * 4;
    let mut index = 0u64;
    loop {
        let mut rgba = vec![0u8; bytes];
        if stdout.read_exact(&mut rgba).is_err() {
            break;
        }
        let pts = start + Duration::from_secs_f64(index as f64 / f64::from(fps));
        index += 1;
        if tx.send(Item::Frame(Frame { pts, size, rgba })).is_err() {
            // Nobody is watching any more.
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
    }
    let _ = child.wait();
    let mut message = String::new();
    let _ = stderr.read_to_string(&mut message);
    let message = message.lines().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_owned());
    // No frames and no complaint means the start was past the end of the
    // video (its length can differ from the audio's by a moment): not an error.
    let _ = tx.send(Item::End(message));
}

// ---- the player -----------------------------------------------------------

enum Event {
    Formats(String, Result<Vec<VideoFormat>, String>),
    File(String, u32, Result<PathBuf, String>),
}

enum Resolved {
    Looking,
    NoVideo,
    Downloading(u32),
    Failed(String),
    Ready { quality: u32, format: VideoFormat, path: PathBuf },
}

enum Lookup<T> {
    Pending,
    Ready(T),
    Failed(String),
}

/// What the video window should say.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// No song, or the window is closed.
    Idle,
    Looking,
    NoVideo,
    Downloading(u32),
    Playing(u32),
    Failed(String),
}

struct Active {
    id: String,
    height: u32,
    decoder: Option<Decoder>,
}

pub struct VideoPlayer {
    ctx: egui::Context,
    tx: mpsc::Sender<Event>,
    rx: Receiver<Event>,
    formats: HashMap<String, Lookup<Vec<VideoFormat>>>,
    files: HashMap<(String, u32), Lookup<PathBuf>>,
    active: Option<Active>,
    shown_for: Option<String>,
    texture: Option<TextureHandle>,
    status: Status,
    decode_error: Option<String>,
}

/// What the app tells the player each frame.
pub struct Wanted<'a> {
    /// The song to show, when the window is open and a song is playing.
    pub id: Option<&'a str>,
    /// Quality cap, by the short side of the picture; 0 for auto.
    pub cap: u32,
    /// The audio clock.
    pub position: Duration,
    pub cache_dir: &'a Path,
}

impl VideoPlayer {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            ctx,
            tx,
            rx,
            formats: HashMap::new(),
            files: HashMap::new(),
            active: None,
            shown_for: None,
            texture: None,
            status: Status::Idle,
            decode_error: None,
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }

    /// The qualities of `id`, best first, once known.
    pub fn heights(&self, id: &str) -> Vec<u32> {
        match self.formats.get(id) {
            Some(Lookup::Ready(formats)) => formats.iter().map(VideoFormat::quality).collect(),
            _ => Vec::new(),
        }
    }

    /// Forgets failures so the next update tries again.
    pub fn retry(&mut self) {
        self.formats.retain(|_, v| !matches!(v, Lookup::Failed(_)));
        self.files.retain(|_, v| !matches!(v, Lookup::Failed(_)));
        self.decode_error = None;
        self.reset();
    }

    /// Restarts decoding from the audio position, after a seek or a new load.
    pub fn reset(&mut self) {
        if let Some(active) = &mut self.active {
            active.decoder = None;
        }
    }

    pub fn update(&mut self, wanted: &Wanted<'_>) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Formats(id, result) => {
                    let lookup = result.map_or_else(Lookup::Failed, Lookup::Ready);
                    self.formats.insert(id, lookup);
                }
                Event::File(id, height, result) => {
                    let lookup = result.map_or_else(Lookup::Failed, Lookup::Ready);
                    self.files.insert((id, height), lookup);
                }
            }
        }

        let Some(id) = wanted.id else {
            self.active = None;
            self.texture = None;
            self.shown_for = None;
            self.status = Status::Idle;
            return;
        };
        if self.shown_for.as_deref() != Some(id) {
            // A different song: don't keep showing the old picture.
            self.shown_for = Some(id.to_owned());
            self.texture = None;
            self.active = None;
            self.decode_error = None;
        }

        let (height, format, path) = match self.resolve(id, wanted.cap, wanted.cache_dir) {
            Resolved::Looking => {
                self.status = Status::Looking;
                return;
            }
            Resolved::NoVideo => {
                self.status = Status::NoVideo;
                return;
            }
            Resolved::Downloading(height) => {
                self.status = Status::Downloading(height);
                return;
            }
            Resolved::Failed(error) => {
                self.status = Status::Failed(error);
                return;
            }
            Resolved::Ready { quality, format, path } => (quality, format, path),
        };
        if let Some(error) = &self.decode_error {
            self.status = Status::Failed(error.clone());
            return;
        }

        // A new quality or a restart needs a fresh decoder; the old picture
        // stays up until the first new frame arrives.
        let stale = self.active.as_ref().is_none_or(|a| a.id != id || a.height != height || a.decoder.is_none());
        if stale {
            let decoder = Decoder::start(&path, wanted.position, size_for(&format), format.fps);
            match decoder {
                Ok(decoder) => self.active = Some(Active { id: id.to_owned(), height, decoder: Some(decoder) }),
                Err(e) => {
                    self.decode_error = Some(e.clone());
                    self.status = Status::Failed(e);
                    return;
                }
            }
        }
        self.status = Status::Playing(height);

        let Some(active) = &mut self.active else { return };
        let Some(decoder) = &mut active.decoder else { return };
        if let Some(frame) = decoder.frame_for(wanted.position) {
            let image = ColorImage::from_rgba_unmultiplied(frame.size, &frame.rgba);
            match &mut self.texture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.texture = Some(self.ctx.load_texture("video-frame", image, TextureOptions::LINEAR)),
            }
        }
        if let Some(Some(error)) = decoder.ended() {
            self.decode_error = Some(error.clone());
            self.status = Status::Failed(error.clone());
        }
    }

    /// Looks up and downloads what `id` needs, one step per call; asks for
    /// nothing twice.
    fn resolve(&mut self, id: &str, cap: u32, cache_dir: &Path) -> Resolved {
        let formats = match self.formats.get(id) {
            None => {
                self.formats.insert(id.to_owned(), Lookup::Pending);
                self.spawn_formats(id);
                return Resolved::Looking;
            }
            Some(Lookup::Pending) => return Resolved::Looking,
            Some(Lookup::Failed(e)) => return Resolved::Failed(e.clone()),
            Some(Lookup::Ready(formats)) => formats.clone(),
        };
        let qualities: Vec<u32> = formats.iter().map(VideoFormat::quality).collect();
        let Some(quality) = pick_height(&qualities, cap) else { return Resolved::NoVideo };
        let format = *formats.iter().find(|f| f.quality() == quality).expect("picked from the list");

        let key = (id.to_owned(), quality);
        match self.files.get(&key) {
            None => {
                self.files.insert(key, Lookup::Pending);
                self.spawn_file(id, quality, cache_dir);
                Resolved::Downloading(quality)
            }
            Some(Lookup::Pending) => Resolved::Downloading(quality),
            Some(Lookup::Failed(e)) => Resolved::Failed(e.clone()),
            Some(Lookup::Ready(path)) => Resolved::Ready { quality, format, path: path.clone() },
        }
    }

    fn spawn_formats(&self, id: &str) {
        let (tx, ctx, id) = (self.tx.clone(), self.ctx.clone(), id.to_owned());
        std::thread::spawn(move || {
            let result = ytdlp::video_formats(&id);
            let _ = tx.send(Event::Formats(id, result));
            ctx.request_repaint();
        });
    }

    fn spawn_file(&self, id: &str, height: u32, cache_dir: &Path) {
        let (tx, ctx, id, dir) = (self.tx.clone(), self.ctx.clone(), id.to_owned(), cache_dir.to_owned());
        std::thread::spawn(move || {
            let result = ytdlp::fetch_video(&id, height, &dir);
            let _ = tx.send(Event::File(id, height, result));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_largest_height_within_the_cap() {
        let all = [1080, 720, 480, 360, 144];
        assert_eq!(pick_height(&all, 0), Some(720), "auto");
        assert_eq!(pick_height(&all, 1080), Some(1080));
        assert_eq!(pick_height(&all, 600), Some(480));
        assert_eq!(pick_height(&all, 100), Some(144), "everything is above the cap: take the smallest");
        assert_eq!(pick_height(&[], 720), None);
    }

    #[test]
    fn size_for_keeps_the_shape_and_stays_even() {
        let f = |w, h| VideoFormat { width: w, height: h, fps: 30.0 };
        assert_eq!(size_for(&f(1280, 720)), (1280, 720));
        assert_eq!(size_for(&f(1920, 1080)), (1280, 720), "wide pictures are scaled down");
        assert_eq!(size_for(&f(3840, 2160)), (1280, 720));
        assert_eq!(size_for(&f(426, 240)), (426, 240));
        assert_eq!(size_for(&f(1080, 1920)), (720, 1280), "vertical video keeps its shape");
        assert_eq!(size_for(&f(720, 1280)), (720, 1280));
        let (w, h) = size_for(&f(853, 480));
        assert!(w % 2 == 0 && h % 2 == 0);
    }

    fn have_ffmpeg() -> bool {
        Command::new(ffmpeg_bin()).arg("-version").output().is_ok()
    }

    /// Makes a short test pattern: `secs` seconds at 10 fps.
    fn test_clip(name: &str, secs: u32) -> Option<PathBuf> {
        if !have_ffmpeg() {
            return None;
        }
        let path = std::env::temp_dir().join(format!("ytmusic-video-{}-{name}.mp4", std::process::id()));
        let status = Command::new(ffmpeg_bin())
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("testsrc=size=320x180:rate=10:duration={secs}"))
            .args(["-pix_fmt", "yuv420p"])
            .arg(&path)
            .status()
            .ok()?;
        status.success().then_some(path)
    }

    fn wait_for(decoder: &mut Decoder, now: Duration) -> Option<Frame> {
        for _ in 0..200 {
            if let Some(frame) = decoder.frame_for(now) {
                return Some(frame);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }

    #[test]
    fn decodes_frames_with_timestamps_and_the_asked_size() {
        let Some(clip) = test_clip("decode", 3) else { return };
        let mut decoder = Decoder::start(&clip, Duration::ZERO, (160, 90), 10.0).unwrap();
        let frame = wait_for(&mut decoder, Duration::from_millis(0)).expect("a first frame");
        assert_eq!(frame.pts, Duration::ZERO);
        assert_eq!(frame.size, [160, 90]);
        assert_eq!(frame.rgba.len(), 160 * 90 * 4);
        assert!(frame.rgba.chunks(4).all(|px| px[3] == 255), "opaque");
        assert!(frame.rgba.iter().any(|b| *b != 0), "not a black frame");
        let _ = std::fs::remove_file(clip);
    }

    #[test]
    fn frames_are_shown_when_their_time_comes_and_late_ones_are_skipped() {
        let Some(clip) = test_clip("pacing", 3) else { return };
        let mut decoder = Decoder::start(&clip, Duration::ZERO, (160, 90), 10.0).unwrap();
        // Let the buffer fill, then ask for a moment well after the first frames.
        std::thread::sleep(Duration::from_millis(600));
        let frame = wait_for(&mut decoder, Duration::from_millis(250)).expect("a frame");
        assert_eq!(frame.pts, Duration::from_millis(200), "the newest frame not later than 0.25 s");
        assert!(decoder.frame_for(Duration::from_millis(250)).is_none(), "the next frame is not due yet");
        let next = wait_for(&mut decoder, Duration::from_millis(300)).expect("the next frame");
        assert_eq!(next.pts, Duration::from_millis(300));
        let _ = std::fs::remove_file(clip);
    }

    #[test]
    fn starting_mid_clip_timestamps_from_there_and_the_end_is_reported() {
        let Some(clip) = test_clip("seek", 2) else { return };
        let mut decoder = Decoder::start(&clip, Duration::from_millis(1500), (160, 90), 10.0).unwrap();
        let first = wait_for(&mut decoder, Duration::from_secs(1500)).expect("frames");
        assert!(first.pts >= Duration::from_millis(1500));
        for _ in 0..200 {
            decoder.frame_for(Duration::from_secs(1500));
            if decoder.ended().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(decoder.ended(), Some(&None), "finished cleanly");
        let _ = std::fs::remove_file(clip);
    }

    #[test]
    fn a_file_that_is_not_a_video_ends_with_an_error() {
        if !have_ffmpeg() {
            return;
        }
        let path = std::env::temp_dir().join(format!("ytmusic-video-{}-garbage.mp4", std::process::id()));
        std::fs::write(&path, b"this is not a video").unwrap();
        let mut decoder = Decoder::start(&path, Duration::ZERO, (160, 90), 10.0).unwrap();
        for _ in 0..200 {
            decoder.frame_for(Duration::from_secs(1));
            if decoder.ended().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(matches!(decoder.ended(), Some(Some(_))), "{:?}", decoder.ended());
        let _ = std::fs::remove_file(path);
    }
}
