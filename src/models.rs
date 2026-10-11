//! Plain data types shared by the API, cache and player layers.

use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub description: String,
    pub thumbnail_url: Option<String>,
    /// Number of items YouTube reports for the playlist.
    pub item_count: u32,
    pub privacy: Privacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Privacy {
    Public,
    Unlisted,
    Private,
}

impl Privacy {
    pub(crate) fn from_api(value: &str) -> Self {
        match value {
            "public" => Self::Public,
            "unlisted" => Self::Unlisted,
            _ => Self::Private,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Unlisted => "unlisted",
            Self::Private => "private",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// YouTube video ID, also the key used for playback.
    pub video_id: String,
    pub title: String,
    /// Uploader or artist channel name, with YouTube's auto-generated
    /// " - Topic" suffix removed.
    pub artist: String,
    /// `None` for live streams and videos whose length is unknown.
    pub duration: Option<Duration>,
    pub thumbnail_url: Option<String>,
    /// YouTube video category; `"10"` is Music.
    pub category_id: Option<String>,
}

impl Track {
    pub const MUSIC_CATEGORY: &'static str = "10";

    pub fn is_music(&self) -> bool {
        self.category_id.as_deref() == Some(Self::MUSIC_CATEGORY)
    }
}

/// A channel the user is subscribed to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
}
