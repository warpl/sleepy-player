//! Everything that talks to YouTube goes through the `yt-dlp` command-line
//! tool. YouTube has no public audio-streaming API, and yt-dlp is the most
//! maintained way to resolve search results and fetch audio streams.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

/// Formats we can decode without extra codecs: AAC in m4a (YouTube's
/// 128 kbps stream, available for nearly every video) and mp3.
const AUDIO_FORMAT: &str = "bestaudio[ext=m4a]/bestaudio[ext=mp3]";

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub duration: Option<Duration>,
}

fn ytdlp_bin() -> String {
    std::env::var("YTDLP").unwrap_or_else(|_| "yt-dlp".to_owned())
}

/// A `yt-dlp` command that does not flash a console window on Windows, where
/// this app has no console of its own.
fn command() -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(ytdlp_bin());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn run(args: &[&str]) -> Result<String, String> {
    let output = command()
        .args(["--no-warnings", "--no-color"])
        .args(args)
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                "yt-dlp was not found. Install it and make sure it is on PATH \
                 (https://github.com/yt-dlp/yt-dlp)."
                    .to_owned()
            }
            _ => format!("failed to start yt-dlp: {e}"),
        })?;

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    let last = stderr
        .lines()
        .rev()
        .find(|l| l.contains("ERROR"))
        .or_else(|| stderr.lines().last())
        .unwrap_or("unknown error");
    Err(last.trim().to_owned())
}

/// Searches YouTube. A plain query uses `ytsearch`; a pasted URL is resolved
/// directly, so single videos and playlists both work.
pub fn search(input: &str, limit: usize) -> Result<Vec<Track>, String> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(Vec::new());
    }

    let target = if input.starts_with("http://") || input.starts_with("https://") {
        input.to_owned()
    } else {
        format!("ytsearch{limit}:{input}")
    };

    let json = run(&["-J", "--flat-playlist", "--skip-download", &target])?;
    parse_tracks(&json)
}

/// Parses yt-dlp's `-J` output, which is either one video object or a
/// playlist-like object with an `entries` array.
pub fn parse_tracks(json: &str) -> Result<Vec<Track>, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| format!("bad yt-dlp output: {e}"))?;

    let tracks = match value.get("entries").and_then(Value::as_array) {
        Some(entries) => entries.iter().filter_map(parse_track).collect(),
        None => parse_track(&value).into_iter().collect(),
    };
    Ok(tracks)
}

fn parse_track(v: &Value) -> Option<Track> {
    // Unavailable playlist entries come through as `null`, which has no id.
    let id = v.get("id")?.as_str()?.to_owned();
    let title = v.get("title").and_then(Value::as_str).unwrap_or("Untitled").to_owned();
    let channel = v
        .get("channel")
        .or_else(|| v.get("uploader"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let duration = v
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(Duration::from_secs_f64);

    Some(Track { id, title, channel, duration })
}

fn check_id(video_id: &str) -> Result<(), String> {
    if video_id.is_empty() || !video_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("refusing unusual video id {video_id:?}"));
    }
    Ok(())
}

/// One picture quality a video is available in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoFormat {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
}

impl VideoFormat {
    /// The size people name a quality by: the short side, so a vertical
    /// 1080x1920 video is "1080p" just like a wide 1920x1080 one.
    pub fn quality(&self) -> u32 {
        self.width.min(self.height)
    }
}

/// Lists the picture qualities of a video (see [`VideoFormat::quality`]), best first. Empty when the video
/// has no picture track. Blocking.
pub fn video_formats(video_id: &str) -> Result<Vec<VideoFormat>, String> {
    check_id(video_id)?;
    let url = format!("https://www.youtube.com/watch?v={video_id}");
    let json = run(&["-J", "--no-playlist", "--skip-download", &url])?;
    parse_video_formats(&json)
}

/// Reads the `formats` of yt-dlp's `-J` output: one entry per distinct
/// quality, keeping the widest and smoothest stream of that height.
pub fn parse_video_formats(json: &str) -> Result<Vec<VideoFormat>, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| format!("bad yt-dlp output: {e}"))?;
    let mut best: std::collections::BTreeMap<u32, VideoFormat> = std::collections::BTreeMap::new();
    for f in value.get("formats").and_then(Value::as_array).into_iter().flatten() {
        let has_picture = f.get("vcodec").and_then(Value::as_str).is_some_and(|c| c != "none");
        let Some(height) = f.get("height").and_then(Value::as_u64).filter(|h| *h > 0 && has_picture) else { continue };
        let height = height as u32;
        let width = f.get("width").and_then(Value::as_u64).filter(|w| *w > 0).map_or(height * 16 / 9, |w| w as u32);
        let fps = f.get("fps").and_then(Value::as_f64).filter(|f| *f > 0.0).map_or(30.0, |f| f as f32);
        let candidate = VideoFormat { width, height, fps };
        best.entry(candidate.quality())
            .and_modify(|b| {
                if (candidate.width, candidate.fps as u32) > (b.width, b.fps as u32) {
                    *b = candidate;
                }
            })
            .or_insert(candidate);
    }
    Ok(best.into_values().rev().collect())
}

/// Returns the cached picture-only stream of a video at `quality` (or the
/// closest below it), downloading it first if needed. Blocking.
pub fn fetch_video(video_id: &str, quality: u32, cache_dir: &Path) -> Result<PathBuf, String> {
    let height = quality;
    check_id(video_id)?;
    let prefix = format!("{video_id}.v{height}.");
    if let Ok(entries) = std::fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let finished = !(name.ends_with(".part") || name.ends_with(".ytdl"));
            if name.starts_with(&prefix) && finished && entry.path().is_file() {
                return Ok(entry.path());
            }
        }
    }
    std::fs::create_dir_all(cache_dir).map_err(|e| format!("cannot create cache dir: {e}"))?;

    let template = cache_dir.join(format!("{video_id}.v{height}.%(ext)s"));
    let template = template.to_string_lossy();
    let url = format!("https://www.youtube.com/watch?v={video_id}");
    // Wide videos are named by their height, vertical ones by their width.
    let format = format!(
        "bestvideo[height={height}][width>={height}]/bestvideo[width={height}][height>width]/bestvideo[height<={height}]/bestvideo[width<={height}]"
    );
    let stdout = run(&["-f", &format, "--no-playlist", "--no-part", "-o", &template, "--print", "after_move:filepath", &url])?;
    stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| PathBuf::from(l.trim()))
        .ok_or_else(|| "yt-dlp did not report the downloaded video".to_owned())
}

/// Returns the cached audio file for a video, downloading it first if needed.
/// Blocking: call from a worker thread, never the UI thread.
pub fn fetch_audio(video_id: &str, cache_dir: &Path) -> Result<PathBuf, String> {
    check_id(video_id)?;

    for ext in ["m4a", "mp3"] {
        let cached = cache_dir.join(format!("{video_id}.{ext}"));
        if cached.is_file() {
            return Ok(cached);
        }
    }

    std::fs::create_dir_all(cache_dir).map_err(|e| format!("cannot create cache dir: {e}"))?;

    let template = cache_dir.join("%(id)s.%(ext)s");
    let template = template.to_string_lossy();
    let url = format!("https://www.youtube.com/watch?v={video_id}");

    let stdout = run(&[
        "-f",
        AUDIO_FORMAT,
        "--no-playlist",
        "--no-part",
        "-o",
        &template,
        "--print",
        "after_move:filepath",
        &url,
    ])?;

    let path = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| PathBuf::from(l.trim()))
        .ok_or_else(|| "yt-dlp did not report the downloaded file".to_owned())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_playlist() {
        let json = r#"{
            "_type": "playlist",
            "entries": [
                {"id": "abc123", "title": "Song A", "channel": "Artist A", "duration": 215.0},
                null,
                {"id": "def456", "title": "Song B", "uploader": "Artist B", "duration": null}
            ]
        }"#;
        let tracks = parse_tracks(json).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, "abc123");
        assert_eq!(tracks[0].channel, "Artist A");
        assert_eq!(tracks[0].duration, Some(Duration::from_secs(215)));
        assert_eq!(tracks[1].channel, "Artist B");
        assert_eq!(tracks[1].duration, None);
    }

    #[test]
    fn parses_single_video() {
        let json = r#"{"id": "xyz", "title": "Solo", "channel": "Chan", "duration": 60}"#;
        let tracks = parse_tracks(json).unwrap();
        assert_eq!(tracks, vec![Track {
            id: "xyz".into(),
            title: "Solo".into(),
            channel: "Chan".into(),
            duration: Some(Duration::from_secs(60)),
        }]);
    }

    #[test]
    fn lists_each_picture_height_once_best_first() {
        let json = r#"{"formats": [
            {"format_id": "140", "vcodec": "none", "acodec": "mp4a.40.2"},
            {"format_id": "sb0", "vcodec": "none", "height": 45, "width": 80},
            {"format_id": "134", "vcodec": "avc1", "height": 360, "width": 640, "fps": 30},
            {"format_id": "243", "vcodec": "vp09", "height": 360, "width": 640, "fps": 30},
            {"format_id": "298", "vcodec": "avc1", "height": 720, "width": 1280, "fps": 60},
            {"format_id": "299", "vcodec": "avc1", "height": 720, "width": 1280, "fps": 30},
            {"format_id": "160", "vcodec": "avc1", "height": 144, "fps": null}
        ]}"#;
        let formats = parse_video_formats(json).unwrap();
        let heights: Vec<u32> = formats.iter().map(|f| f.height).collect();
        assert_eq!(heights, [720, 360, 144]);
        assert_eq!(formats[0].fps, 60.0, "the smoother 720p stream wins");
        assert_eq!((formats[2].width, formats[2].fps), (256, 30.0), "missing width and fps get defaults");
    }

    #[test]
    fn a_video_with_only_audio_has_no_picture_formats() {
        let json = r#"{"formats": [{"vcodec": "none", "acodec": "opus"}]}"#;
        assert!(parse_video_formats(json).unwrap().is_empty());
        assert!(parse_video_formats(r#"{"id": "x"}"#).unwrap().is_empty());
    }

    #[test]
    fn vertical_videos_are_named_by_their_short_side() {
        let json = r#"{"formats": [
            {"vcodec": "avc1", "height": 1920, "width": 1080, "fps": 30},
            {"vcodec": "avc1", "height": 1280, "width": 720, "fps": 30},
            {"vcodec": "avc1", "height": 640, "width": 360, "fps": 30}
        ]}"#;
        let formats = parse_video_formats(json).unwrap();
        assert_eq!(formats.iter().map(VideoFormat::quality).collect::<Vec<_>>(), [1080, 720, 360]);
        assert_eq!((formats[0].width, formats[0].height), (1080, 1920));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_tracks("not json").is_err());
    }
}
