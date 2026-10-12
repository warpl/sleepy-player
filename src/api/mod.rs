//! Typed access to the signed-in user's YouTube library.
//!
//! This uses the **official YouTube Data API v3**, authenticated with the
//! OAuth token from [`crate::auth`]. That keeps the client within Google's
//! terms, but it also bounds what is possible:
//!
//! | Wanted                      | Status                                             |
//! |-----------------------------|----------------------------------------------------|
//! | Playlists you created       | yes (`my_playlists`, `playlist_tracks`)            |
//! | Playlists saved from others | not exposed (`mine=true` returns owned ones only)  |
//! | Liked songs                 | yes, as the "liked videos" playlist; see below     |
//! | Subscribed artists/channels | yes (`subscriptions`)                              |
//! | Search                      | yes (`search_music`), 100 quota units per call     |
//! | Like / unlike a song        | yes (`rate`), needs the `youtube` scope, 51 units  |
//! | Watch / play history        | not exposed by the API (removed in 2016)           |
//! | Saved albums, YTM mixes     | not exposed                                        |
//! | Song / artist radio         | not exposed (`relatedToVideoId` was removed)       |
//!
//! The "LM" (Liked Music) playlist that YouTube Music shows is not reachable
//! either. [`YtMusicClient::liked_music`] approximates it by filtering the
//! liked-videos playlist to the Music category.
//!
//! Quota: the default allowance is 10,000 units per day. List calls cost 1
//! unit per page of up to 50 items, so syncing a large library costs a few
//! hundred units; each search costs 100.

mod parse;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::auth::{AuthError, TokenManager};
use crate::models::{Channel, Playlist, Track};
use parse::{
    ChannelDto, Page, PlaylistDto, PlaylistItemDto, SearchDto, SubscriptionDto, VideoDetails, VideoDto, video_details,
};

const DEFAULT_BASE_URL: &str = "https://www.googleapis.com/youtube/v3";
const PAGE_SIZE: &str = "50";
/// `videos.list` accepts at most 50 ids per request.
const VIDEO_BATCH: usize = 50;
/// Hard stop so a misbehaving server can never loop us forever.
const MAX_PAGES: usize = 1_000;
const MAX_ATTEMPTS: u32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("YouTube API quota exhausted; it resets daily (Pacific time)")]
    QuotaExceeded,
    #[error("YouTube refused the request: {0}")]
    Forbidden(String),
    /// What YouTube could not find: the request and the reason it gave.
    #[error("YouTube could not find {0}")]
    NotFound(String),
    #[error("YouTube API error {status}: {message}")]
    Http { status: u16, message: String },
    #[error("unexpected response: {0}")]
    Malformed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rating {
    Like,
    /// Removes an existing like.
    None,
}

impl Rating {
    fn as_str(self) -> &'static str {
        match self {
            Self::Like => "like",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Deserialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    message: String,
    #[serde(default)]
    errors: Vec<ErrorItem>,
}

#[derive(Debug, Deserialize)]
struct ErrorItem {
    #[serde(default)]
    reason: String,
}

#[derive(Clone)]
pub struct YtMusicClient {
    http: reqwest::Client,
    tokens: Arc<TokenManager>,
    base_url: String,
    retry_delay: Duration,
}

impl YtMusicClient {
    pub fn new(tokens: Arc<TokenManager>) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("static client configuration is valid"),
            tokens,
            base_url: DEFAULT_BASE_URL.to_owned(),
            retry_delay: Duration::from_millis(500),
        }
    }

    /// Points the client at another server, e.g. a local test double.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    // ---- library --------------------------------------------------------

    /// The user's own and saved playlists. Cost: 1 unit per 50 playlists.
    pub async fn my_playlists(&self) -> Result<Vec<Playlist>, ApiError> {
        let items: Vec<PlaylistDto> = match self
            .get_all("playlists", &[("part", "snippet,contentDetails,status"), ("mine", "true")])
            .await
        {
            Ok(items) => items,
            // An account that has never had a YouTube channel has no playlists,
            // and YouTube answers "channel not found" instead of an empty list.
            Err(ApiError::NotFound(_)) => Vec::new(),
            Err(other) => return Err(other),
        };
        Ok(items.into_iter().map(Playlist::from).collect())
    }

    /// Every playable track of a playlist, in order, with durations.
    /// Deleted and private videos are skipped. Cost: ~1 unit per 50 tracks,
    /// twice (items, then durations).
    pub async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>, ApiError> {
        let items: Vec<PlaylistItemDto> = self
            .get_all(
                "playlistItems",
                &[("part", "snippet,contentDetails"), ("playlistId", playlist_id)],
            )
            .await?;
        let mut tracks: Vec<Track> = items.into_iter().filter_map(PlaylistItemDto::into_track).collect();
        self.attach_video_details(&mut tracks).await?;
        Ok(tracks)
    }

    /// Everything the user has liked, including non-music videos.
    pub async fn liked_videos(&self) -> Result<Vec<Track>, ApiError> {
        let channels: Page<ChannelDto> = self
            .get_json("channels", &[("part", "contentDetails"), ("mine", "true")])
            .await?;
        if let Some(likes) = channels.items.into_iter().next().and_then(ChannelDto::likes_playlist_id) {
            match self.playlist_tracks(&likes).await {
                Ok(tracks) => return Ok(tracks),
                // Fall through to the direct query below.
                Err(ApiError::NotFound(_)) => {}
                Err(other) => return Err(other),
            }
        }
        // A Google account without a YouTube channel has no likes playlist to
        // find through its channel, yet its likes exist. Ask for them directly.
        self.rated_videos().await
    }

    /// The videos the signed-in user has rated "like", newest first. Unlike
    /// the likes playlist this needs no channel, and the answer already
    /// carries durations and categories. Costs 1 quota unit per 50 videos.
    async fn rated_videos(&self) -> Result<Vec<Track>, ApiError> {
        match self
            .get_all::<VideoDto>("videos", &[("part", "snippet,contentDetails"), ("myRating", "like")])
            .await
        {
            Ok(items) => Ok(items.into_iter().filter_map(VideoDto::into_track).collect()),
            Err(ApiError::NotFound(_)) => Ok(Vec::new()),
            Err(other) => Err(other),
        }
    }

    /// Liked videos restricted to the Music category: the closest the public
    /// API gets to YouTube Music's "Liked Music".
    pub async fn liked_music(&self) -> Result<Vec<Track>, ApiError> {
        Ok(self.liked_videos().await?.into_iter().filter(Track::is_music).collect())
    }

    /// Channels the user subscribes to (artists included).
    pub async fn subscriptions(&self) -> Result<Vec<Channel>, ApiError> {
        let items: Vec<SubscriptionDto> = match self
            .get_all("subscriptions", &[("part", "snippet"), ("mine", "true"), ("order", "alphabetical")])
            .await
        {
            Ok(items) => items,
            // No channel, no subscriptions (see `my_playlists`).
            Err(ApiError::NotFound(_)) => Vec::new(),
            Err(other) => return Err(other),
        };
        Ok(items.into_iter().filter_map(SubscriptionDto::into_channel).collect())
    }

    /// Searches YouTube for music videos. Cost: 100 units + 1 for durations.
    pub async fn search_music(&self, query: &str, limit: u8) -> Result<Vec<Track>, ApiError> {
        let max = limit.clamp(1, 50).to_string();
        let page: Page<SearchDto> = self
            .get_json(
                "search",
                &[
                    ("part", "snippet"),
                    ("type", "video"),
                    ("videoCategoryId", "10"),
                    ("q", query),
                    ("maxResults", &max),
                ],
            )
            .await?;
        let mut tracks: Vec<Track> = page.items.into_iter().filter_map(SearchDto::into_track).collect();
        self.attach_video_details(&mut tracks).await?;
        Ok(tracks)
    }

    /// Likes a video, or removes the like. Setting a rating is idempotent.
    /// Needs the `youtube` scope (see [`TokenManager::can_rate`]) and costs
    /// 50 quota units per call.
    pub async fn rate(&self, video_id: &str, rating: Rating) -> Result<(), ApiError> {
        self.request(Method::POST, "videos/rate", &[("id", video_id), ("rating", rating.as_str())])
            .await
            .map(|_| ())
    }

    /// The signed-in user's current rating of a video: [`Rating::Like`], or
    /// [`Rating::None`] for no rating (dislikes count as none here). Costs 1
    /// quota unit; used to confirm that a like really took effect.
    pub async fn get_rating(&self, video_id: &str) -> Result<Rating, ApiError> {
        #[derive(Deserialize)]
        struct Item {
            #[serde(default)]
            rating: String,
        }
        let page: Page<Item> = self.get_json("videos/getRating", &[("id", video_id)]).await?;
        match page.items.into_iter().next() {
            Some(item) if item.rating == "like" => Ok(Rating::Like),
            Some(_) => Ok(Rating::None),
            None => Err(ApiError::NotFound("the video".to_owned())),
        }
    }

    // ---- internals ------------------------------------------------------

    /// Fills in duration and category, which playlist items do not carry.
    async fn attach_video_details(&self, tracks: &mut [Track]) -> Result<(), ApiError> {
        let mut details: HashMap<String, VideoDetails> = HashMap::with_capacity(tracks.len());
        let ids: Vec<&str> = tracks.iter().map(|t| t.video_id.as_str()).collect();

        for batch in ids.chunks(VIDEO_BATCH) {
            let joined = batch.join(",");
            let page: Page<VideoDto> = self
                .get_json("videos", &[("part", "snippet,contentDetails"), ("id", &joined)])
                .await?;
            details.extend(video_details(page.items));
        }

        for track in tracks {
            if let Some(d) = details.get(&track.video_id) {
                track.duration = d.duration;
                track.category_id = d.category_id.clone();
            }
        }
        Ok(())
    }

    /// Follows `nextPageToken` until the collection is exhausted.
    async fn get_all<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        params: &[(&str, &str)],
    ) -> Result<Vec<T>, ApiError> {
        let mut all = Vec::new();
        let mut token: Option<String> = None;

        for _ in 0..MAX_PAGES {
            let mut query: Vec<(&str, &str)> = params.to_vec();
            query.push(("maxResults", PAGE_SIZE));
            if let Some(t) = token.as_deref() {
                query.push(("pageToken", t));
            }

            let page: Page<T> = self.get_json(endpoint, &query).await?;
            all.extend(page.items);

            match page.next_page_token {
                None => return Ok(all),
                Some(next) if token.as_deref() == Some(next.as_str()) => {
                    return Err(ApiError::Malformed("pagination token did not advance".into()));
                }
                Some(next) => token = Some(next),
            }
        }
        Err(ApiError::Malformed(format!("more than {MAX_PAGES} pages")))
    }

    async fn get_json<T: DeserializeOwned>(&self, endpoint: &str, query: &[(&str, &str)]) -> Result<T, ApiError> {
        let body = self.request(Method::GET, endpoint, query).await?;
        serde_json::from_str(&body).map_err(|e| ApiError::Malformed(e.to_string()))
    }

    /// Sends one authenticated request and returns the response body (empty
    /// for `204 No Content`). Refreshes the token once on 401 and retries
    /// transient failures; only idempotent calls are made through here.
    async fn request(&self, method: Method, endpoint: &str, query: &[(&str, &str)]) -> Result<String, ApiError> {
        let url = format!("{}/{endpoint}", self.base_url);
        let mut token = self.tokens.access_token().await?;
        let mut refreshed = false;
        let mut attempt = 0;

        loop {
            let mut builder = self.http.request(method.clone(), &url).bearer_auth(&token).query(query);
            if method == Method::POST {
                // Our POSTs carry their data in the query string. Google answers
                // a POST without a Content-Length header with 411 "Length Required".
                builder = builder.header(reqwest::header::CONTENT_LENGTH, 0);
            }
            let response = builder.send().await;

            let response = match response {
                Ok(r) => r,
                // Connection-level failures are retried a couple of times. That
                // includes a pooled connection the server closed while idle,
                // which surfaces as a request error and is common after a pause.
                Err(e) if (e.is_connect() || e.is_timeout() || e.is_request()) && attempt + 1 < MAX_ATTEMPTS => {
                    attempt += 1;
                    tokio::time::sleep(self.retry_delay * 2u32.pow(attempt - 1)).await;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };

            let status = response.status();
            if status.is_success() {
                return Ok(response.text().await?);
            }

            if status == StatusCode::UNAUTHORIZED && !refreshed {
                // The token may have been revoked or expired early: refresh once.
                token = self.tokens.refresh_after_rejection(&token).await?;
                refreshed = true;
                continue;
            }

            let transient = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            let body = response.text().await.unwrap_or_default();
            let error = classify_error(status, &body);
            if transient && !matches!(error, ApiError::QuotaExceeded) && attempt + 1 < MAX_ATTEMPTS {
                attempt += 1;
                tokio::time::sleep(self.retry_delay * 2u32.pow(attempt - 1)).await;
                continue;
            }
            return Err(match error {
                ApiError::NotFound(detail) => ApiError::NotFound(format!("\"{endpoint}\" ({detail})")),
                other => other,
            });
        }
    }
}

fn classify_error(status: StatusCode, body: &str) -> ApiError {
    let (message, reason) = match serde_json::from_str::<ErrorEnvelope>(body) {
        Ok(env) => (env.error.message, env.error.errors.into_iter().next().map(|e| e.reason).unwrap_or_default()),
        Err(_) => (String::new(), String::new()),
    };

    match status {
        StatusCode::UNAUTHORIZED => ApiError::Auth(AuthError::ReauthRequired),
        StatusCode::NOT_FOUND => {
            let detail = if reason.is_empty() { message } else if message.is_empty() { reason } else { format!("{reason}: {message}") };
            ApiError::NotFound(detail)
        }
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
            if matches!(reason.as_str(), "quotaExceeded" | "dailyLimitExceeded" | "rateLimitExceeded") =>
        {
            ApiError::QuotaExceeded
        }
        StatusCode::FORBIDDEN => ApiError::Forbidden(if reason.is_empty() { message } else { format!("{reason}: {message}") }),
        _ => {
            // Non-JSON replies (proxies, front ends) have no message of their own.
            let message = if message.is_empty() {
                status.canonical_reason().unwrap_or("no details").to_owned()
            } else {
                message
            };
            ApiError::Http { status: status.as_u16(), message }
        }
    }
}

#[cfg(test)]
mod tests;
