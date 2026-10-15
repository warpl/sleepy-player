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

/// Where a song comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum Source {
    #[default]
    YouTube,
    SoundCloud,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::YouTube => "YouTube",
            Self::SoundCloud => "SoundCloud",
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    /// Unique across sources: a YouTube video id as is, or `sc-<n>` for
    /// SoundCloud. Also names the cached audio file.
    pub id: String,
    pub title: String,
    pub channel: String,
    pub duration: Option<Duration>,
    pub source: Source,
    /// Cover art, when it is not a YouTube thumbnail derived from the id.
    pub thumbnail: Option<String>,
    /// The song's own web page, for downloading (SoundCloud) and "open".
    pub page_url: Option<String>,
    /// When it was liked in the app, in Unix seconds. Only kept for songs liked
    /// in the app itself (SoundCloud), where nothing else records it.
    #[serde(default)]
    pub liked_at: Option<u64>,
}

impl Track {
    pub fn youtube(id: String, title: String, channel: String, duration: Option<Duration>) -> Self {
        Self { id, title, channel, duration, source: Source::YouTube, thumbnail: None, page_url: None, liked_at: None }
    }

    /// Whether the YouTube video with this id is the song itself (so it has
    /// a video to show, can be liked, and so on).
    pub fn is_youtube(&self) -> bool {
        self.source == Source::YouTube
    }
}

fn ytdlp_bin() -> String {
    std::env::var("YTDLP").unwrap_or_else(|_| "yt-dlp".to_owned())
}

/// Folders where Homebrew and MacPorts put tools such as `yt-dlp` and `ffmpeg`.
const MAC_TOOL_DIRS: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"];

/// `path` with `extra` added at the end, each folder once.
fn path_with(path: Option<std::ffi::OsString>, extra: &[&str]) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    for dir in extra {
        let dir = PathBuf::from(dir);
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// The `PATH` for helper programs. An app opened from Finder starts with a bare
/// `PATH` that lacks Homebrew, so `yt-dlp` and `ffmpeg` would not be found even
/// though they work in Terminal; the usual folders are added on macOS.
pub fn tool_path() -> std::ffi::OsString {
    let extra: &[&str] = if cfg!(target_os = "macos") { &MAC_TOOL_DIRS } else { &[] };
    path_with(std::env::var_os("PATH"), extra)
}

/// A `yt-dlp` command that does not flash a console window on Windows, where
/// this app has no console of its own.
fn command() -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(ytdlp_bin());
    command.env("PATH", tool_path());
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

/// Searches SoundCloud.
pub fn search_soundcloud(query: &str, limit: usize) -> Result<Vec<Track>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let json = run(&["-J", "--flat-playlist", "--skip-download", &format!("scsearch{limit}:{query}")])?;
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

    if is_soundcloud(v) {
        let page_url = v.get("webpage_url").or_else(|| v.get("url")).and_then(Value::as_str).map(str::to_owned);
        // The artwork is a bigger picture than the rows need; take the last
        // listed, which is the largest, when there is no single `thumbnail`.
        let thumbnail = v
            .get("thumbnail")
            .and_then(Value::as_str)
            .or_else(|| v.get("thumbnails")?.as_array()?.last()?.get("url")?.as_str())
            .map(str::to_owned);
        return Some(Track {
            id: format!("sc-{}", id.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'), "_")),
            title,
            channel,
            duration,
            source: Source::SoundCloud,
            thumbnail,
            page_url,
            liked_at: None,
        });
    }
    Some(Track::youtube(id, title, channel, duration))
}

/// Whether a yt-dlp entry is a SoundCloud track.
fn is_soundcloud(v: &Value) -> bool {
    let key = |name: &str| v.get(name).and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
    key("ie_key").starts_with("soundcloud")
        || key("extractor_key").starts_with("soundcloud")
        || ["webpage_url", "url"].iter().any(|k| key(k).contains("soundcloud.com"))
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

/// SoundCloud serves progressive mp3 for most tracks; m4a is the fallback.
const SOUNDCLOUD_AUDIO_FORMAT: &str = "bestaudio[ext=mp3]/bestaudio[ext=m4a]";

/// Returns the cached audio file for a song, downloading it first if needed.
/// Blocking: call from a worker thread, never the UI thread.
pub fn fetch_audio(track: &Track, cache_dir: &Path) -> Result<PathBuf, String> {
    check_id(&track.id)?;
    if let Some(cached) = cached_audio(cache_dir, &track.id) {
        return Ok(cached);
    }
    std::fs::create_dir_all(cache_dir).map_err(|e| format!("cannot create cache dir: {e}"))?;

    let (url, format) = match track.source {
        Source::YouTube => (format!("https://www.youtube.com/watch?v={}", track.id), AUDIO_FORMAT),
        Source::SoundCloud => {
            let url = track.page_url.clone().ok_or("this SoundCloud track has no link to download from")?;
            (url, SOUNDCLOUD_AUDIO_FORMAT)
        }
    };
    download_audio(&url, format, cache_dir, &track.id)
}

fn cached_audio(cache_dir: &Path, stem: &str) -> Option<PathBuf> {
    ["m4a", "mp3"].iter().map(|ext| cache_dir.join(format!("{stem}.{ext}"))).find(|p| p.is_file())
}

fn download_audio(url: &str, format: &str, cache_dir: &Path, stem: &str) -> Result<PathBuf, String> {
    let template = cache_dir.join(format!("{stem}.%(ext)s"));
    let template = template.to_string_lossy();
    let stdout = run(&["-f", format, "--no-playlist", "--no-part", "-o", &template, "--print", "after_move:filepath", url])?;
    stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| PathBuf::from(l.trim()))
        .ok_or_else(|| "yt-dlp did not report the downloaded file".to_owned())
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
        assert_eq!(tracks, vec![Track::youtube("xyz".into(), "Solo".into(), "Chan".into(), Some(Duration::from_secs(60)))]);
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
    fn soundcloud_entries_are_recognized_and_get_their_own_ids() {
        let json = r#"{"entries": [
            {"id": "123456", "title": "Night Walk", "uploader": "Lo Fi Fox", "duration": 181.4,
             "ie_key": "Soundcloud", "url": "https://api.soundcloud.com/tracks/123456",
             "thumbnails": [{"url": "small"}, {"url": "large"}]},
            {"id": "9", "title": "By page", "uploader": "X", "webpage_url": "https://soundcloud.com/x/by-page"},
            {"id": "abc", "title": "A YouTube one", "channel": "Chan", "url": "https://www.youtube.com/watch?v=abc"}
        ]}"#;
        let tracks = parse_tracks(json).unwrap();
        assert_eq!(tracks[0].id, "sc-123456");
        assert_eq!(tracks[0].source, Source::SoundCloud);
        assert_eq!(tracks[0].channel, "Lo Fi Fox");
        assert_eq!(tracks[0].thumbnail.as_deref(), Some("large"));
        assert_eq!(tracks[0].page_url.as_deref(), Some("https://api.soundcloud.com/tracks/123456"));
        assert_eq!(tracks[1].source, Source::SoundCloud, "recognized by its page address too");
        assert_eq!((tracks[2].id.as_str(), tracks[2].source), ("abc", Source::YouTube));
    }

    #[test]
    fn soundcloud_ids_are_safe_file_names() {
        let json = r#"{"id": "soundcloud:tracks:77/../x", "title": "t", "ie_key": "Soundcloud", "url": "https://soundcloud.com/a/b"}"#;
        let track = parse_tracks(json).unwrap().remove(0);
        assert!(check_id(&track.id).is_ok(), "{}", track.id);
    }

    #[test]
    fn homebrew_folders_are_added_once_to_a_bare_path() {
        let bare = Some(std::ffi::OsString::from("/usr/bin:/bin"));
        let joined = path_with(bare, &MAC_TOOL_DIRS);
        let dirs: Vec<_> = std::env::split_paths(&joined).map(|p| p.to_string_lossy().into_owned()).collect();
        assert_eq!(dirs, ["/usr/bin", "/bin", "/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"]);

        let already = Some(std::ffi::OsString::from("/opt/homebrew/bin:/usr/bin"));
        let dirs: Vec<_> = std::env::split_paths(&path_with(already, &["/opt/homebrew/bin"])).collect();
        assert_eq!(dirs.len(), 2, "no duplicates");
        assert!(path_with(None, &[]).is_empty(), "no PATH and nothing to add stays empty");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_tracks("not json").is_err());
    }
}
