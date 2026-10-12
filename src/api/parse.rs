//! Wire formats of the YouTube Data API v3 and their conversion to
//! [`crate::models`].

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;

use crate::models::{Channel, Playlist, Privacy, Track};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page<T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
    pub next_page_token: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Thumbnails {
    medium: Option<Thumbnail>,
    high: Option<Thumbnail>,
    default: Option<Thumbnail>,
    standard: Option<Thumbnail>,
    maxres: Option<Thumbnail>,
}

#[derive(Debug, Deserialize)]
struct Thumbnail {
    url: String,
}

impl Thumbnails {
    /// 320x180 is plenty for list rows; fall back to whatever exists.
    fn best(self) -> Option<String> {
        [self.medium, self.high, self.default, self.standard, self.maxres]
            .into_iter()
            .flatten()
            .map(|t| t.url)
            .next()
    }
}

// ---- playlists --------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct PlaylistDto {
    id: String,
    #[serde(default)]
    snippet: PlaylistSnippet,
    #[serde(default, rename = "contentDetails")]
    content_details: PlaylistContentDetails,
    #[serde(default)]
    status: Status,
}

#[derive(Debug, Default, Deserialize)]
struct PlaylistSnippet {
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    thumbnails: Thumbnails,
}

#[derive(Debug, Default, Deserialize)]
struct PlaylistContentDetails {
    #[serde(default, rename = "itemCount")]
    item_count: u32,
}

#[derive(Debug, Default, Deserialize)]
struct Status {
    #[serde(default, rename = "privacyStatus")]
    privacy_status: String,
}

impl From<PlaylistDto> for Playlist {
    fn from(dto: PlaylistDto) -> Self {
        Playlist {
            id: dto.id,
            title: dto.snippet.title,
            description: dto.snippet.description,
            thumbnail_url: dto.snippet.thumbnails.best(),
            item_count: dto.content_details.item_count,
            privacy: Privacy::from_api(&dto.status.privacy_status),
        }
    }
}

// ---- playlist items ---------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct PlaylistItemDto {
    #[serde(default)]
    snippet: PlaylistItemSnippet,
    #[serde(default, rename = "contentDetails")]
    content_details: PlaylistItemContentDetails,
}

#[derive(Debug, Default, Deserialize)]
struct PlaylistItemSnippet {
    #[serde(default)]
    title: String,
    #[serde(rename = "videoOwnerChannelTitle")]
    video_owner_channel_title: Option<String>,
    #[serde(default)]
    thumbnails: Thumbnails,
}

#[derive(Debug, Default, Deserialize)]
struct PlaylistItemContentDetails {
    #[serde(rename = "videoId")]
    video_id: Option<String>,
}

impl PlaylistItemDto {
    /// `None` for deleted and private videos, which the API still lists as
    /// placeholder rows without an owner channel.
    pub fn into_track(self) -> Option<Track> {
        let video_id = self.content_details.video_id?;
        let owner = self.snippet.video_owner_channel_title?;
        Some(Track {
            video_id,
            title: self.snippet.title,
            artist: clean_artist(&owner),
            duration: None,
            thumbnail_url: self.snippet.thumbnails.best(),
            category_id: None,
        })
    }
}

// ---- videos -----------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct VideoDto {
    id: String,
    #[serde(default)]
    snippet: VideoSnippet,
    #[serde(default, rename = "contentDetails")]
    content_details: VideoContentDetails,
}

#[derive(Debug, Default, Deserialize)]
struct VideoSnippet {
    #[serde(rename = "categoryId")]
    category_id: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "channelTitle")]
    channel_title: Option<String>,
    #[serde(default)]
    thumbnails: Thumbnails,
}

#[derive(Debug, Default, Deserialize)]
struct VideoContentDetails {
    duration: Option<String>,
}

impl VideoDto {
    /// A full track from a `videos` entry, which (unlike a playlist item)
    /// carries its own duration and category.
    pub fn into_track(self) -> Option<Track> {
        let duration = self.content_details.duration.as_deref().and_then(parse_iso8601_duration);
        let artist = self.snippet.channel_title.as_deref().map(clean_artist)?;
        Some(Track {
            video_id: self.id,
            title: self.snippet.title,
            artist,
            duration,
            thumbnail_url: self.snippet.thumbnails.best(),
            category_id: self.snippet.category_id,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VideoDetails {
    pub duration: Option<Duration>,
    pub category_id: Option<String>,
}

pub(crate) fn video_details(videos: Vec<VideoDto>) -> HashMap<String, VideoDetails> {
    videos
        .into_iter()
        .map(|v| {
            let details = VideoDetails {
                duration: v.content_details.duration.as_deref().and_then(parse_iso8601_duration),
                category_id: v.snippet.category_id,
            };
            (v.id, details)
        })
        .collect()
}

// ---- subscriptions ----------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct SubscriptionDto {
    #[serde(default)]
    snippet: SubscriptionSnippet,
}

#[derive(Debug, Default, Deserialize)]
struct SubscriptionSnippet {
    #[serde(default)]
    title: String,
    #[serde(default, rename = "resourceId")]
    resource_id: ResourceId,
    #[serde(default)]
    thumbnails: Thumbnails,
}

#[derive(Debug, Default, Deserialize)]
struct ResourceId {
    #[serde(rename = "channelId")]
    channel_id: Option<String>,
}

impl SubscriptionDto {
    pub fn into_channel(self) -> Option<Channel> {
        Some(Channel {
            id: self.snippet.resource_id.channel_id?,
            title: self.snippet.title,
            thumbnail_url: self.snippet.thumbnails.best(),
        })
    }
}

// ---- search -----------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct SearchDto {
    #[serde(default)]
    id: SearchId,
    #[serde(default)]
    snippet: SearchSnippet,
}

#[derive(Debug, Default, Deserialize)]
struct SearchId {
    #[serde(rename = "videoId")]
    video_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SearchSnippet {
    #[serde(default)]
    title: String,
    #[serde(default, rename = "channelTitle")]
    channel_title: String,
    #[serde(default)]
    thumbnails: Thumbnails,
}

impl SearchDto {
    pub fn into_track(self) -> Option<Track> {
        Some(Track {
            video_id: self.id.video_id?,
            title: decode_html_entities(&self.snippet.title),
            artist: clean_artist(&decode_html_entities(&self.snippet.channel_title)),
            duration: None,
            thumbnail_url: self.snippet.thumbnails.best(),
            category_id: None,
        })
    }
}

// ---- channels (to find the "liked videos" playlist) --------------------

#[derive(Debug, Deserialize)]
pub(crate) struct ChannelDto {
    #[serde(default, rename = "contentDetails")]
    content_details: ChannelContentDetails,
}

#[derive(Debug, Default, Deserialize)]
struct ChannelContentDetails {
    #[serde(default, rename = "relatedPlaylists")]
    related_playlists: RelatedPlaylists,
}

#[derive(Debug, Default, Deserialize)]
struct RelatedPlaylists {
    likes: Option<String>,
}

impl ChannelDto {
    pub fn likes_playlist_id(self) -> Option<String> {
        self.content_details.related_playlists.likes
    }
}

// ---- helpers ----------------------------------------------------------

/// YouTube auto-generates artist channels named "<Artist> - Topic".
pub(crate) fn clean_artist(channel_title: &str) -> String {
    channel_title.strip_suffix(" - Topic").unwrap_or(channel_title).trim().to_owned()
}

/// Parses ISO 8601 durations as YouTube emits them (`PT3M25S`, `PT1H`,
/// `P1DT2H`). Zero-length values, which YouTube uses for live streams, give
/// `None`.
pub(crate) fn parse_iso8601_duration(input: &str) -> Option<Duration> {
    let rest = input.strip_prefix('P')?;
    let (date_part, time_part) = match rest.split_once('T') {
        Some((d, t)) => (d, t),
        None => (rest, ""),
    };

    let mut seconds: u64 = 0;
    for (part, units) in [(date_part, [('D', 86_400u64)].as_slice()), (time_part, [('H', 3600), ('M', 60), ('S', 1)].as_slice())] {
        let mut number = String::new();
        for c in part.chars() {
            if c.is_ascii_digit() {
                number.push(c);
                continue;
            }
            let (_, factor) = units.iter().find(|(unit, _)| *unit == c)?;
            seconds = seconds.checked_add(number.parse::<u64>().ok()?.checked_mul(*factor)?)?;
            number.clear();
        }
        if !number.is_empty() {
            return None;
        }
    }
    (seconds > 0).then(|| Duration::from_secs(seconds))
}

/// `search.list` returns titles with HTML entities escaped.
pub(crate) fn decode_html_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let decoded = tail.find(';').filter(|&end| end <= 10).and_then(|end| {
            let ch = match &tail[1..end] {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                entity => entity
                    .strip_prefix('#')
                    .and_then(|n| match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => n.parse().ok(),
                    })
                    .and_then(char::from_u32),
            }?;
            Some((ch, end + 1))
        });
        match decoded {
            Some((ch, consumed)) => {
                out.push(ch);
                rest = &tail[consumed..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_youtube_durations() {
        assert_eq!(parse_iso8601_duration("PT3M25S"), Some(Duration::from_secs(205)));
        assert_eq!(parse_iso8601_duration("PT1H"), Some(Duration::from_secs(3600)));
        assert_eq!(parse_iso8601_duration("PT1H2M3S"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_iso8601_duration("P1DT2H"), Some(Duration::from_secs(93_600)));
        assert_eq!(parse_iso8601_duration("PT45S"), Some(Duration::from_secs(45)));
    }

    #[test]
    fn rejects_zero_and_malformed_durations() {
        assert_eq!(parse_iso8601_duration("P0D"), None); // live streams
        assert_eq!(parse_iso8601_duration("PT0S"), None);
        assert_eq!(parse_iso8601_duration(""), None);
        assert_eq!(parse_iso8601_duration("3:25"), None);
        assert_eq!(parse_iso8601_duration("PT3"), None);
        assert_eq!(parse_iso8601_duration("PT3X"), None);
        assert_eq!(parse_iso8601_duration("PT99999999999999999999S"), None);
    }

    #[test]
    fn strips_topic_suffix_only() {
        assert_eq!(clean_artist("Daft Punk - Topic"), "Daft Punk");
        assert_eq!(clean_artist("Daft Punk"), "Daft Punk");
        assert_eq!(clean_artist("Topic - Band"), "Topic - Band");
    }

    #[test]
    fn decodes_html_entities() {
        assert_eq!(decode_html_entities("Rock &amp; Roll"), "Rock & Roll");
        assert_eq!(decode_html_entities("it&#39;s &quot;fine&quot;"), "it's \"fine\"");
        assert_eq!(decode_html_entities("&#x1F3B5; note"), "🎵 note");
        assert_eq!(decode_html_entities("AT&T and &unknown; stay"), "AT&T and &unknown; stay");
        assert_eq!(decode_html_entities("trailing &"), "trailing &");
    }

    #[test]
    fn deleted_and_private_items_are_dropped() {
        let json = r#"{"snippet":{"title":"Deleted video"},"contentDetails":{"videoId":"abc"}}"#;
        let dto: PlaylistItemDto = serde_json::from_str(json).unwrap();
        assert!(dto.into_track().is_none());
    }

    #[test]
    fn playlist_item_maps_to_track() {
        let json = r#"{
            "snippet":{"title":"Song","videoOwnerChannelTitle":"Artist - Topic",
                "thumbnails":{"default":{"url":"d"},"medium":{"url":"m"}}},
            "contentDetails":{"videoId":"vid1"}}"#;
        let track = serde_json::from_str::<PlaylistItemDto>(json).unwrap().into_track().unwrap();
        assert_eq!(track.video_id, "vid1");
        assert_eq!(track.artist, "Artist");
        assert_eq!(track.thumbnail_url.as_deref(), Some("m"));
        assert_eq!(track.duration, None);
    }

    #[test]
    fn playlist_maps_with_defaults_for_missing_fields() {
        let json = r#"{"id":"PL1","snippet":{"title":"Mix"},"contentDetails":{"itemCount":7},"status":{"privacyStatus":"unlisted"}}"#;
        let playlist: Playlist = serde_json::from_str::<PlaylistDto>(json).unwrap().into();
        assert_eq!(playlist.title, "Mix");
        assert_eq!(playlist.item_count, 7);
        assert_eq!(playlist.privacy, Privacy::Unlisted);
        assert_eq!(playlist.description, "");

        let bare: Playlist = serde_json::from_str::<PlaylistDto>(r#"{"id":"PL2"}"#).unwrap().into();
        assert_eq!(bare.privacy, Privacy::Private);
    }
}
