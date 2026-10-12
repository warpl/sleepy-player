//! SQLite mirror of the user's library.
//!
//! The UI reads from here, never from the network, so the app starts
//! instantly and works offline. [`sync_library`] refreshes the mirror in the
//! background. The schema is versioned with `PRAGMA user_version`.

mod sync;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Row, Transaction, params, params_from_iter};

use crate::models::{Channel, Playlist, Privacy, Track};

pub use sync::{SyncError, SyncReport, sync_library};

const SCHEMA_VERSION: i64 = 2;

const SCHEMA_V1: &str = "
CREATE TABLE playlists (
    id            TEXT PRIMARY KEY,
    title         TEXT NOT NULL,
    description   TEXT NOT NULL,
    thumbnail_url TEXT,
    item_count    INTEGER NOT NULL,
    privacy       TEXT NOT NULL,
    sort_order    INTEGER NOT NULL
);
CREATE TABLE tracks (
    video_id      TEXT PRIMARY KEY,
    title         TEXT NOT NULL,
    artist        TEXT NOT NULL,
    duration_ms   INTEGER,
    thumbnail_url TEXT,
    category_id   TEXT
);
CREATE TABLE playlist_tracks (
    playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    video_id    TEXT NOT NULL REFERENCES tracks(video_id),
    PRIMARY KEY (playlist_id, position)
);
CREATE INDEX idx_playlist_tracks_video ON playlist_tracks(video_id);
CREATE TABLE liked_tracks (
    position INTEGER PRIMARY KEY,
    video_id TEXT NOT NULL REFERENCES tracks(video_id)
);
CREATE TABLE subscriptions (
    position      INTEGER PRIMARY KEY,
    id            TEXT NOT NULL UNIQUE,
    title         TEXT NOT NULL,
    thumbnail_url TEXT
);
CREATE TABLE sync_state (
    resource  TEXT PRIMARY KEY,
    synced_at INTEGER NOT NULL
);
";

/// Version 2 remembers when each like was made, so likes from different
/// places can be listed in one order. 0 means "before we started counting".
const SCHEMA_V2: &str = "ALTER TABLE liked_tracks ADD COLUMN liked_at INTEGER NOT NULL DEFAULT 0;";

/// Hides videos known not to be music. Tracks with no category yet (just
/// liked from search, say) stay visible until the next sync classifies them.
const MUSIC_ONLY: &str = "(t.category_id IS NULL OR t.category_id = '10')";

/// Track counts for the sidebar.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Counts {
    pub liked: usize,
    /// Tracks per playlist id; playlists with no tracks are absent.
    pub playlists: HashMap<String, usize>,
}

pub const RESOURCE_PLAYLISTS: &str = "playlists";
pub const RESOURCE_LIKED: &str = "liked";
pub const RESOURCE_SUBSCRIPTIONS: &str = "subscriptions";

pub fn playlist_resource(id: &str) -> String {
    format!("playlist:{id}")
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the cache was written by a newer version (schema {found}, this build supports {supported})")]
    SchemaTooNew { found: i64, supported: i64 },
    #[error("unknown playlist: {0}")]
    UnknownPlaylist(String),
    #[error("cache worker failed: {0}")]
    Worker(String),
}

pub struct Cache {
    conn: Connection,
}

impl Cache {
    /// `<cache dir>/ytmusic/library.db`
    pub fn default_path() -> std::path::PathBuf {
        dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("library.db")
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, CacheError> {
        if let Some(dir) = path.as_ref().parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, CacheError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, CacheError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // WAL lets the UI read while a sync writes; NORMAL is safe with WAL
        // and this data can always be re-synced anyway.
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;

        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(CacheError::SchemaTooNew { found: version, supported: SCHEMA_VERSION });
        }
        if version < 1 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V1} PRAGMA user_version = 1; COMMIT;"))?;
        }
        if version < 2 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version = 2; COMMIT;"))?;
        }
        Ok(Self { conn })
    }

    // ---- playlists ------------------------------------------------------

    /// Makes the cached playlist list equal to `playlists`. Playlists that no
    /// longer exist are removed together with their track lists.
    pub fn replace_playlists(&mut self, playlists: &[Playlist]) -> Result<(), CacheError> {
        let tx = self.conn.transaction()?;
        {
            let mut upsert = tx.prepare(
                "INSERT INTO playlists (id, title, description, thumbnail_url, item_count, privacy, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                    title = excluded.title, description = excluded.description,
                    thumbnail_url = excluded.thumbnail_url, item_count = excluded.item_count,
                    privacy = excluded.privacy, sort_order = excluded.sort_order",
            )?;
            for (order, p) in playlists.iter().enumerate() {
                upsert.execute(params![
                    p.id,
                    p.title,
                    p.description,
                    p.thumbnail_url,
                    p.item_count,
                    p.privacy.as_str(),
                    order as i64
                ])?;
            }
        }

        let keep: std::collections::HashSet<&str> = playlists.iter().map(|p| p.id.as_str()).collect();
        let existing: Vec<String> = tx
            .prepare("SELECT id FROM playlists")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for id in existing.iter().filter(|id| !keep.contains(id.as_str())) {
            tx.execute("DELETE FROM playlists WHERE id = ?1", [id])?;
            tx.execute("DELETE FROM sync_state WHERE resource = ?1", [playlist_resource(id)])?;
        }

        prune_tracks(&tx)?;
        mark_synced(&tx, RESOURCE_PLAYLISTS)?;
        tx.commit()?;
        Ok(())
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, description, thumbnail_url, item_count, privacy
             FROM playlists ORDER BY sort_order",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Playlist {
                id: r.get(0)?,
                title: r.get(1)?,
                description: r.get(2)?,
                thumbnail_url: r.get(3)?,
                item_count: r.get(4)?,
                privacy: Privacy::from_api(&r.get::<_, String>(5)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Replaces the tracks of an already-cached playlist.
    pub fn replace_playlist_tracks(&mut self, playlist_id: &str, tracks: &[Track]) -> Result<(), CacheError> {
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM playlists WHERE id = ?1)", [playlist_id], |r| r.get(0))?;
        if !exists {
            return Err(CacheError::UnknownPlaylist(playlist_id.to_owned()));
        }

        upsert_tracks(&tx, tracks)?;
        tx.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?1", [playlist_id])?;
        {
            let mut insert =
                tx.prepare("INSERT INTO playlist_tracks (playlist_id, position, video_id) VALUES (?1, ?2, ?3)")?;
            for (position, track) in tracks.iter().enumerate() {
                insert.execute(params![playlist_id, position as i64, track.video_id])?;
            }
        }
        prune_tracks(&tx)?;
        mark_synced(&tx, &playlist_resource(playlist_id))?;
        tx.commit()?;
        Ok(())
    }

    pub fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>, CacheError> {
        self.playlist_tracks_filtered(playlist_id, false)
    }

    /// Like [`Cache::playlist_tracks`], optionally hiding non-music videos.
    pub fn playlist_tracks_filtered(&self, playlist_id: &str, music_only: bool) -> Result<Vec<Track>, CacheError> {
        let filter = if music_only { format!("AND {MUSIC_ONLY}") } else { String::new() };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT t.video_id, t.title, t.artist, t.duration_ms, t.thumbnail_url, t.category_id
             FROM playlist_tracks pt JOIN tracks t ON t.video_id = pt.video_id
             WHERE pt.playlist_id = ?1 {filter} ORDER BY pt.position"
        ))?;
        let rows = stmt.query_map([playlist_id], track_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // ---- liked ----------------------------------------------------------

    /// Makes the cached likes equal to `tracks` (newest first). Likes already
    /// known keep the time they had; one seen for the first time is dated now,
    /// except in the very first sync, where nothing is known about when any
    /// was made and they all count as old.
    pub fn replace_liked(&mut self, tracks: &[Track]) -> Result<(), CacheError> {
        let tx = self.conn.transaction()?;
        let first_sync = tx
            .query_row("SELECT 1 FROM sync_state WHERE resource = ?1", [RESOURCE_LIKED], |_| Ok(()))
            .is_err();
        let known: HashMap<String, i64> = {
            let mut stmt = tx.prepare("SELECT video_id, liked_at FROM liked_tracks")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        let now = unix_now() as i64;
        upsert_tracks(&tx, tracks)?;
        tx.execute("DELETE FROM liked_tracks", [])?;
        {
            let mut insert =
                tx.prepare("INSERT INTO liked_tracks (position, video_id, liked_at) VALUES (?1, ?2, ?3)")?;
            for (position, track) in tracks.iter().enumerate() {
                let liked_at = known.get(&track.video_id).copied().unwrap_or(if first_sync { 0 } else { now });
                insert.execute(params![position as i64, track.video_id, liked_at])?;
            }
        }
        prune_tracks(&tx)?;
        mark_synced(&tx, RESOURCE_LIKED)?;
        tx.commit()?;
        Ok(())
    }

    pub fn liked_count(&self) -> Result<usize, CacheError> {
        let count: i64 = self.conn.query_row("SELECT COUNT(*) FROM liked_tracks", [], |r| r.get(0))?;
        Ok(count.max(0) as usize)
    }

    pub fn liked(&self) -> Result<Vec<Track>, CacheError> {
        self.liked_filtered(false)
    }

    /// Like [`Cache::liked`], optionally hiding non-music videos. Newest first.
    pub fn liked_filtered(&self, music_only: bool) -> Result<Vec<Track>, CacheError> {
        let filter = if music_only { format!("WHERE {MUSIC_ONLY}") } else { String::new() };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT t.video_id, t.title, t.artist, t.duration_ms, t.thumbnail_url, t.category_id
             FROM liked_tracks l JOIN tracks t ON t.video_id = l.video_id {filter} ORDER BY l.position"
        ))?;
        let rows = stmt.query_map([], track_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When each liked video was liked, in Unix seconds; 0 when unknown.
    pub fn liked_times(&self) -> Result<HashMap<String, u64>, CacheError> {
        let mut stmt = self.conn.prepare("SELECT video_id, liked_at FROM liked_tracks")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// IDs of every liked video, for drawing like buttons.
    pub fn liked_ids(&self) -> Result<HashSet<String>, CacheError> {
        let mut stmt = self.conn.prepare("SELECT video_id FROM liked_tracks")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records a like made in the app so the list is right before the next
    /// sync. The track goes to the front; liking twice keeps one entry.
    pub fn add_liked(&mut self, track: &Track) -> Result<(), CacheError> {
        let tx = self.conn.transaction()?;
        upsert_tracks(&tx, std::slice::from_ref(track))?;
        tx.execute("DELETE FROM liked_tracks WHERE video_id = ?1", [&track.video_id])?;
        tx.execute(
            "INSERT INTO liked_tracks (position, video_id, liked_at)
             VALUES ((SELECT COALESCE(MIN(position), 1) - 1 FROM liked_tracks), ?1, ?2)",
            params![track.video_id, unix_now() as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_liked(&mut self, video_id: &str) -> Result<(), CacheError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM liked_tracks WHERE video_id = ?1", [video_id])?;
        prune_tracks(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Track counts per playlist and for likes.
    pub fn counts(&self, music_only: bool) -> Result<Counts, CacheError> {
        let filter = if music_only { format!("WHERE {MUSIC_ONLY}") } else { String::new() };

        let liked: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM liked_tracks l JOIN tracks t ON t.video_id = l.video_id {filter}"),
            [],
            |r| r.get(0),
        )?;

        let mut stmt = self.conn.prepare(&format!(
            "SELECT pt.playlist_id, COUNT(*) FROM playlist_tracks pt
             JOIN tracks t ON t.video_id = pt.video_id {filter} GROUP BY pt.playlist_id"
        ))?;
        let playlists = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as usize)))?
            .collect::<Result<HashMap<_, _>, _>>()?;

        Ok(Counts { liked: liked.max(0) as usize, playlists })
    }

    // ---- subscriptions --------------------------------------------------

    pub fn replace_subscriptions(&mut self, channels: &[Channel]) -> Result<(), CacheError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM subscriptions", [])?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO subscriptions (position, id, title, thumbnail_url) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO NOTHING",
            )?;
            for (position, c) in channels.iter().enumerate() {
                insert.execute(params![position as i64, c.id, c.title, c.thumbnail_url])?;
            }
        }
        mark_synced(&tx, RESOURCE_SUBSCRIPTIONS)?;
        tx.commit()?;
        Ok(())
    }

    pub fn subscriptions(&self) -> Result<Vec<Channel>, CacheError> {
        let mut stmt = self.conn.prepare("SELECT id, title, thumbnail_url FROM subscriptions ORDER BY position")?;
        let rows = stmt.query_map([], |r| Ok(Channel { id: r.get(0)?, title: r.get(1)?, thumbnail_url: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // ---- search & state -------------------------------------------------

    /// Searches the cached library offline. Every whitespace-separated word
    /// must appear in the title or the artist (case-insensitive).
    pub fn search_tracks(&self, query: &str, limit: usize) -> Result<Vec<Track>, CacheError> {
        self.search_tracks_filtered(query, limit, false)
    }

    /// Like [`Cache::search_tracks`], optionally hiding non-music videos.
    pub fn search_tracks_filtered(&self, query: &str, limit: usize, music_only: bool) -> Result<Vec<Track>, CacheError> {
        let words: Vec<String> = query.split_whitespace().map(|w| format!("%{}%", escape_like(w))).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }

        let mut filter =
            vec!["(t.title LIKE ? ESCAPE '\\' OR t.artist LIKE ? ESCAPE '\\')"; words.len()].join(" AND ");
        if music_only {
            filter = format!("{filter} AND {MUSIC_ONLY}");
        }
        let sql = format!(
            "SELECT t.video_id, t.title, t.artist, t.duration_ms, t.thumbnail_url, t.category_id
             FROM tracks t WHERE {filter} ORDER BY t.title COLLATE NOCASE LIMIT {}",
            limit.min(i64::MAX as usize)
        );
        let mut stmt = self.conn.prepare(&sql)?;
        // Each word is bound twice: once for the title and once for the artist.
        let params = words.iter().flat_map(|w| [w, w]);
        let rows = stmt.query_map(params_from_iter(params), track_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Removes every cached item and sync timestamp, e.g. on sign-out.
    pub fn clear(&mut self) -> Result<(), CacheError> {
        let tx = self.conn.transaction()?;
        for table in ["playlist_tracks", "liked_tracks", "subscriptions", "playlists", "tracks", "sync_state"] {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Unix seconds of the last successful sync of `resource`, if any.
    pub fn last_synced(&self, resource: &str) -> Result<Option<u64>, CacheError> {
        let value: Option<i64> = self
            .conn
            .query_row("SELECT synced_at FROM sync_state WHERE resource = ?1", [resource], |r| r.get(0))
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        Ok(value.map(|v| v.max(0) as u64))
    }
}

/// Shareable handle for async code. SQLite calls block, so they run on
/// Tokio's blocking pool; a mutex serializes them on the single connection.
#[derive(Clone)]
pub struct CacheHandle(Arc<Mutex<Cache>>);

impl CacheHandle {
    pub fn new(cache: Cache) -> Self {
        Self(Arc::new(Mutex::new(cache)))
    }

    pub async fn run<R, F>(&self, f: F) -> Result<R, CacheError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Cache) -> Result<R, CacheError> + Send + 'static,
    {
        let inner = Arc::clone(&self.0);
        tokio::task::spawn_blocking(move || {
            // A panic in an earlier closure must not brick the cache for good.
            let mut guard = inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            f(&mut guard)
        })
        .await
        .map_err(|e| CacheError::Worker(e.to_string()))?
    }
}

fn upsert_tracks(tx: &Transaction<'_>, tracks: &[Track]) -> Result<(), CacheError> {
    let mut stmt = tx.prepare(
        "INSERT INTO tracks (video_id, title, artist, duration_ms, thumbnail_url, category_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(video_id) DO UPDATE SET
            title = excluded.title, artist = excluded.artist, duration_ms = excluded.duration_ms,
            thumbnail_url = excluded.thumbnail_url, category_id = excluded.category_id",
    )?;
    for t in tracks {
        stmt.execute(params![
            t.video_id,
            t.title,
            t.artist,
            t.duration.map(|d| d.as_millis() as i64),
            t.thumbnail_url,
            t.category_id
        ])?;
    }
    Ok(())
}

/// Deletes tracks that no playlist or like refers to any more.
fn prune_tracks(tx: &Transaction<'_>) -> Result<(), CacheError> {
    tx.execute(
        "DELETE FROM tracks WHERE video_id NOT IN
            (SELECT video_id FROM playlist_tracks UNION SELECT video_id FROM liked_tracks)",
        [],
    )?;
    Ok(())
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn mark_synced(tx: &Transaction<'_>, resource: &str) -> Result<(), CacheError> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    tx.execute(
        "INSERT INTO sync_state (resource, synced_at) VALUES (?1, ?2)
         ON CONFLICT(resource) DO UPDATE SET synced_at = excluded.synced_at",
        params![resource, now],
    )?;
    Ok(())
}

fn track_from_row(r: &Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        video_id: r.get(0)?,
        title: r.get(1)?,
        artist: r.get(2)?,
        duration: r.get::<_, Option<i64>>(3)?.map(|ms| Duration::from_millis(ms.max(0) as u64)),
        thumbnail_url: r.get(4)?,
        category_id: r.get(5)?,
    })
}

/// Escapes `%`, `_` and the escape character itself for use in `LIKE`.
fn escape_like(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
