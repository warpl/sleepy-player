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
        let tracks = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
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
            self.tracks.insert(0, track.clone());
            true
        };
        self.save().map(|()| liked)
    }

    fn save(&self) -> std::io::Result<()> {
        write_atomically(&self.path, &serde_json::to_vec_pretty(&self.tracks).map_err(std::io::Error::other)?)
    }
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
        assert_eq!(reloaded.tracks(), [song(7)], "title, cover and page address are kept");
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
