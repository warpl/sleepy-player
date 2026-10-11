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

/// Returns the cached audio file for a video, downloading it first if needed.
/// Blocking: call from a worker thread, never the UI thread.
pub fn fetch_audio(video_id: &str, cache_dir: &Path) -> Result<PathBuf, String> {
    if !video_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("refusing unusual video id {video_id:?}"));
    }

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
    fn rejects_garbage() {
        assert!(parse_tracks("not json").is_err());
    }
}
