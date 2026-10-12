//! Spotify through its official Web API: sign-in (OAuth 2.0 with PKCE, the
//! same flow as Google's), the user's playlists and liked songs, and catalog
//! search.
//!
//! The API only describes music; Spotify's audio is protected and cannot be
//! played outside its own apps, so the player finds each song's audio on
//! YouTube instead (see `ytdlp::fetch_audio`).
//!
//! # Spotify dashboard setup
//! 1. Create an app at <https://developer.spotify.com/dashboard>.
//! 2. Add the redirect URI `http://127.0.0.1:8888/callback` exactly.
//! 3. Copy the app's **Client ID**; no secret is needed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::{AuthError, OAuthClient, OAuthConfig, TokenManager, store_for};

const DEFAULT_BASE_URL: &str = "https://api.spotify.com/v1";
const PAGE_SIZE: usize = 50;
/// Upper bound on pages followed for one list: 200 pages of 50 is 10,000 songs.
const MAX_PAGES: usize = 200;
const MAX_ATTEMPTS: u32 = 3;
/// The longest a rate-limit pause is honored before giving up.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum SpotifyError {
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error("Spotify error {status}: {message}")]
    Http { status: u16, message: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("unexpected response from Spotify: {0}")]
    Malformed(String),
}

// ---- configuration ----------------------------------------------------------

/// The app's Spotify client ID: environment first, then a small file.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SpotifyConfig {
    pub client_id: String,
}

impl SpotifyConfig {
    pub fn new(client_id: &str) -> Self {
        Self { client_id: client_id.trim().to_owned() }
    }

    /// Spotify client IDs are 32 hexadecimal characters.
    pub fn is_plausible(&self) -> bool {
        self.client_id.len() == 32 && self.client_id.chars().all(|c| c.is_ascii_hexdigit())
    }

    /// `<config dir>/ytmusic/spotify.json`
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("spotify.json")
    }

    /// `SLEEPY_SPOTIFY_CLIENT_ID` if set, otherwise the file.
    pub fn load() -> Option<Self> {
        let from_env = std::env::var("SLEEPY_SPOTIFY_CLIENT_ID").ok().map(|id| Self::new(&id));
        from_env.filter(|c| !c.client_id.is_empty()).or_else(|| Self::load_from(&Self::default_path()))
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let config: Self = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        (!config.client_id.is_empty()).then_some(config)
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)
    }
}

// ---- data ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct SpotifyTrack {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration: Option<Duration>,
    /// Cover art, the smallest image that is at least 128 px wide.
    pub image: Option<String>,
}

impl SpotifyTrack {
    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }

    pub fn url(&self) -> String {
        format!("https://open.spotify.com/track/{}", self.id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpotifyPlaylist {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub tracks: u32,
}

/// One song from a Spotify track object; `None` for podcasts, local files and
/// anything else that is not a normal catalog track.
pub fn parse_track(v: &Value) -> Option<SpotifyTrack> {
    if v.get("is_local").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    if v.get("type").and_then(Value::as_str).is_some_and(|t| t != "track") {
        return None;
    }
    let id = v.get("id")?.as_str()?.to_owned();
    let title = v.get("name")?.as_str()?.to_owned();
    let artists = v
        .get("artists")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.get("name")?.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let album = v.pointer("/album/name").and_then(Value::as_str).unwrap_or_default().to_owned();
    let duration = v.get("duration_ms").and_then(Value::as_u64).filter(|ms| *ms > 0).map(Duration::from_millis);
    Some(SpotifyTrack { id, title, artists, album, duration, image: pick_image(v.pointer("/album/images")) })
}

/// The smallest image that is still sharp at the sizes the app draws (128 px).
fn pick_image(images: Option<&Value>) -> Option<String> {
    let images = images?.as_array()?;
    let width = |i: &&Value| i.get("width").and_then(Value::as_u64).unwrap_or(0);
    let mut sorted: Vec<&Value> = images.iter().collect();
    sorted.sort_by_key(width);
    let chosen = sorted.iter().find(|i| width(i) >= 128).or(sorted.last())?;
    chosen.get("url")?.as_str().map(str::to_owned)
}

pub fn parse_playlist(v: &Value) -> Option<SpotifyPlaylist> {
    let id = v.get("id")?.as_str()?.to_owned();
    let name = v.get("name").and_then(Value::as_str).unwrap_or("Untitled").to_owned();
    let owner = v.pointer("/owner/display_name").and_then(Value::as_str).unwrap_or_default().to_owned();
    // The count lives under `tracks` (older shape) or `items` (newer).
    let tracks = v
        .pointer("/tracks/total")
        .or_else(|| v.pointer("/items/total"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    Some(SpotifyPlaylist { id, name, owner, tracks })
}

/// The track inside a library or playlist entry, which wraps it as `track`
/// (older shape) or `item` (newer).
fn entry_track(entry: &Value) -> Option<SpotifyTrack> {
    parse_track(entry.get("track").or_else(|| entry.get("item"))?)
}

// ---- the client ---------------------------------------------------------------

#[derive(Clone)]
pub struct SpotifyClient {
    http: reqwest::Client,
    tokens: Arc<TokenManager>,
    base_url: String,
    retry_delay: Duration,
}

impl SpotifyClient {
    /// A client with its own sign-in, kept in the OS keyring (or a private
    /// file) apart from the Google sign-in.
    pub fn with_client_id(config: &SpotifyConfig) -> Self {
        let oauth = OAuthClient::new(OAuthConfig::spotify(&config.client_id));
        let tokens = Arc::new(TokenManager::new(oauth, store_for("spotify-oauth", "spotify-token.json")));
        let mut client = Self::new(tokens);
        // For tests and proxies.
        if let Ok(base) = std::env::var("SLEEPY_SPOTIFY_API_BASE") {
            client.base_url = base.trim_end_matches('/').to_owned();
        }
        client
    }

    pub fn new(tokens: Arc<TokenManager>) -> Self {
        Self {
            http: reqwest::Client::builder().timeout(Duration::from_secs(30)).build().expect("static client configuration is valid"),
            tokens,
            base_url: DEFAULT_BASE_URL.to_owned(),
            retry_delay: Duration::from_millis(500),
        }
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    pub fn tokens(&self) -> &Arc<TokenManager> {
        &self.tokens
    }

    /// The signed-in user's display name.
    pub async fn display_name(&self) -> Result<String, SpotifyError> {
        let me = self.get("me", &[]).await?;
        let name = me.get("display_name").and_then(Value::as_str).or_else(|| me.get("id").and_then(Value::as_str));
        Ok(name.unwrap_or("Spotify").to_owned())
    }

    pub async fn playlists(&self) -> Result<Vec<SpotifyPlaylist>, SpotifyError> {
        let items = self.get_all("me/playlists", &[]).await?;
        Ok(items.iter().filter_map(parse_playlist).collect())
    }

    /// Everything the user has saved with the heart.
    pub async fn liked_tracks(&self) -> Result<Vec<SpotifyTrack>, SpotifyError> {
        let items = self.get_all("me/tracks", &[]).await?;
        Ok(items.iter().filter_map(entry_track).collect())
    }

    pub async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<SpotifyTrack>, SpotifyError> {
        // Spotify has been renaming this endpoint from `tracks` to `items`:
        // use the new name and fall back to the old if it is not found.
        let items = match self.get_all(&format!("playlists/{playlist_id}/items"), &[]).await {
            Err(SpotifyError::Http { status: 404, .. }) => self.get_all(&format!("playlists/{playlist_id}/tracks"), &[]).await?,
            other => other?,
        };
        Ok(items.iter().filter_map(entry_track).collect())
    }

    pub async fn search(&self, query: &str, limit: u8) -> Result<Vec<SpotifyTrack>, SpotifyError> {
        let limit = limit.clamp(1, 50).to_string();
        let found = self.get("search", &[("q", query), ("type", "track"), ("limit", &limit)]).await?;
        let items = found.pointer("/tracks/items").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(items.iter().filter_map(parse_track).collect())
    }

    // ---- internals ----

    /// Follows a paged list by offset until it ends.
    async fn get_all(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<Vec<Value>, SpotifyError> {
        let mut all = Vec::new();
        for page in 0..MAX_PAGES {
            let offset = (page * PAGE_SIZE).to_string();
            let limit = PAGE_SIZE.to_string();
            let mut query = params.to_vec();
            query.push(("limit", &limit));
            query.push(("offset", &offset));
            let body = self.get(endpoint, &query).await?;
            let items = body.get("items").and_then(Value::as_array).ok_or_else(|| SpotifyError::Malformed("no `items` list".into()))?;
            let received = items.len();
            all.extend(items.iter().cloned());
            let more = body.get("next").is_some_and(|n| !n.is_null());
            if !more || received == 0 {
                return Ok(all);
            }
        }
        Err(SpotifyError::Malformed(format!("more than {MAX_PAGES} pages")))
    }

    /// One authenticated GET. Refreshes the token once on 401, waits out a
    /// rate limit (`429` with `Retry-After`) and retries transient failures.
    async fn get(&self, endpoint: &str, query: &[(&str, &str)]) -> Result<Value, SpotifyError> {
        let url = format!("{}/{endpoint}", self.base_url);
        let mut token = self.tokens.access_token().await?;
        let mut refreshed = false;
        let mut attempt = 0;

        loop {
            let response = match self.http.get(&url).bearer_auth(&token).query(query).send().await {
                Ok(r) => r,
                Err(e) if (e.is_connect() || e.is_timeout() || e.is_request()) && attempt + 1 < MAX_ATTEMPTS => {
                    attempt += 1;
                    tokio::time::sleep(self.retry_delay * 2u32.pow(attempt - 1)).await;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };

            let status = response.status();
            if status.is_success() {
                let body = response.text().await?;
                return serde_json::from_str(&body).map_err(|e| SpotifyError::Malformed(e.to_string()));
            }
            if status == StatusCode::UNAUTHORIZED && !refreshed {
                token = self.tokens.refresh_after_rejection(&token).await?;
                refreshed = true;
                continue;
            }

            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .map(Duration::from_secs);
            let transient = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            let body = response.text().await.unwrap_or_default();
            if transient && attempt + 1 < MAX_ATTEMPTS {
                attempt += 1;
                let wait = retry_after.unwrap_or(self.retry_delay * 2u32.pow(attempt - 1));
                if wait <= MAX_RETRY_WAIT {
                    tokio::time::sleep(wait).await;
                    continue;
                }
            }
            return Err(classify_error(status, &body));
        }
    }
}

fn classify_error(status: StatusCode, body: &str) -> SpotifyError {
    if status == StatusCode::UNAUTHORIZED {
        return SpotifyError::Auth(AuthError::ReauthRequired);
    }
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_owned))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("no details").to_owned());
    SpotifyError::Http { status: status.as_u16(), message }
}

#[cfg(test)]
mod tests;
