//! Liked songs from sites the app has no account for (SoundCloud), kept in a
//! small file of their own and shown in "Liked songs" next to the songs
//! liked on YouTube.

use std::path::{Path, PathBuf};

use crate::ytdlp::Track;

pub struct LocalLikes {
    path: PathBuf,
    /// Newest like first.
    tracks: Vec<Track>,
}

impl LocalLikes {
    /// `<config dir>/ytmusic/liked-local.json`
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("liked-local.json")
    }

    pub fn load() -> Self {
        Self::load_from(Self::default_path())
    }

    /// A missing or unreadable file is an empty list, so a bad file never
    /// stops the app from starting.
    pub fn load_from(path: PathBuf) -> Self {
        let mut tracks: Vec<Track> =
            std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        // Files from before likes had times: date them by when the file last changed,
        // which is when the newest of them was liked.
        let stamp = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(now_unix, |d| d.as_secs());
        for track in &mut tracks {
            track.liked_at.get_or_insert(stamp);
        }
        Self { path, tracks }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.tracks.iter().any(|t| t.id == id)
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Likes `track`, or removes the like if it was liked. Returns whether it
    /// is liked now. The change stands even if the file cannot be written; the
    /// error says so.
    pub fn toggle(&mut self, track: &Track) -> Result<bool, std::io::Error> {
        let liked = if let Some(at) = self.tracks.iter().position(|t| t.id == track.id) {
            self.tracks.remove(at);
            false
        } else {
            self.tracks.insert(0, Track { liked_at: Some(now_unix()), ..track.clone() });
            true
        };
        self.save().map(|()| liked)
    }

    fn save(&self) -> std::io::Result<()> {
        write_atomically(&self.path, &serde_json::to_vec_pretty(&self.tracks).map_err(std::io::Error::other)?)
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Writes beside the target and renames, so a crash cannot leave half a file.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::ytdlp::Source;

    fn song(n: u32) -> Track {
        Track {
            id: format!("sc-{n}"),
            title: format!("Song {n}"),
            channel: "Fox".into(),
            duration: Some(Duration::from_secs(180)),
            source: Source::SoundCloud,
            thumbnail: Some("https://example.com/c.jpg".into()),
            page_url: Some(format!("https://soundcloud.com/fox/{n}")),
            liked_at: None,
        }
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ytmusic-likes-{}-{name}", std::process::id())).join("liked-local.json")
    }

    #[test]
    fn liking_adds_newest_first_and_unliking_removes() {
        let path = temp_path("toggle");
        let mut likes = LocalLikes::load_from(path.clone());
        assert!(likes.toggle(&song(1)).unwrap());
        assert!(likes.toggle(&song(2)).unwrap());
        assert_eq!(likes.tracks().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["sc-2", "sc-1"]);
        assert!(likes.contains("sc-1") && likes.len() == 2);

        assert!(!likes.toggle(&song(1)).unwrap(), "liking again removes the like");
        assert!(!likes.contains("sc-1"));
        assert_eq!(likes.len(), 1, "never listed twice");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn likes_survive_a_restart_with_everything_needed_to_play_them() {
        let path = temp_path("persist");
        let mut likes = LocalLikes::load_from(path.clone());
        likes.toggle(&song(7)).unwrap();
        let reloaded = LocalLikes::load_from(path.clone());
        let kept = &reloaded.tracks()[0];
        assert_eq!(Track { liked_at: None, ..kept.clone() }, song(7), "title, cover and page address are kept");
        assert!(kept.liked_at.is_some_and(|t| t > 1_700_000_000), "and so is when it was liked");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn files_from_before_likes_had_times_get_one() {
        let path = temp_path("legacy");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = r#"[{"id":"sc-1","title":"Old","channel":"Fox","duration":null,"source":"SoundCloud","thumbnail":null,"page_url":null}]"#;
        std::fs::write(&path, old).unwrap();
        let likes = LocalLikes::load_from(path.clone());
        assert!(likes.tracks()[0].liked_at.is_some_and(|t| t > 1_700_000_000));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_and_broken_files_are_an_empty_list() {
        let path = temp_path("broken");
        assert_eq!(LocalLikes::load_from(path.clone()).len(), 0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(LocalLikes::load_from(path.clone()).len(), 0);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_file_that_cannot_be_written_still_changes_the_list_and_says_so() {
        // The "directory" is a file, so creating it fails.
        let blocker = std::env::temp_dir().join(format!("ytmusic-likes-{}-blocker", std::process::id()));
        std::fs::write(&blocker, "x").unwrap();
        let mut likes = LocalLikes::load_from(blocker.join("liked-local.json"));
        assert!(likes.toggle(&song(1)).is_err());
        assert!(likes.contains("sc-1"));
        let _ = std::fs::remove_file(blocker);
    }
}
