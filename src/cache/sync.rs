//! Pulls the library from the API into the cache.

use tokio_util::sync::CancellationToken;

use super::{CacheError, CacheHandle};
use crate::api::{ApiError, YtMusicClient};

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Cache(#[from] CacheError),
    #[error("sync was cancelled")]
    Cancelled,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub playlists: usize,
    /// Tracks across all successfully synced playlists.
    pub tracks: usize,
    pub liked: usize,
    pub subscriptions: usize,
    /// `(resource, reason)` for parts that failed but did not stop the sync.
    /// Their previously cached data is left untouched.
    pub failed: Vec<(String, String)>,
}

/// Errors that make every further request pointless.
fn is_fatal(error: &ApiError) -> bool {
    matches!(error, ApiError::Auth(_) | ApiError::QuotaExceeded)
}

fn check(cancel: &CancellationToken) -> Result<(), SyncError> {
    if cancel.is_cancelled() { Err(SyncError::Cancelled) } else { Ok(()) }
}

/// Refreshes playlists, their tracks, liked songs and subscriptions.
///
/// A failure in one playlist, the likes or the subscriptions is recorded in
/// the report and the rest continues. Authentication and quota errors abort,
/// because every remaining request would fail the same way.
pub async fn sync_library(
    client: &YtMusicClient,
    cache: &CacheHandle,
    cancel: &CancellationToken,
) -> Result<SyncReport, SyncError> {
    let mut report = SyncReport::default();

    check(cancel)?;
    let playlists = client.my_playlists().await?;
    report.playlists = playlists.len();
    {
        let playlists = playlists.clone();
        cache.run(move |c| c.replace_playlists(&playlists)).await?;
    }

    for playlist in &playlists {
        check(cancel)?;
        match client.playlist_tracks(&playlist.id).await {
            Ok(tracks) => {
                report.tracks += tracks.len();
                let id = playlist.id.clone();
                cache.run(move |c| c.replace_playlist_tracks(&id, &tracks)).await?;
            }
            Err(e) if is_fatal(&e) => return Err(e.into()),
            Err(e) => report.failed.push((playlist.id.clone(), e.to_string())),
        }
    }

    check(cancel)?;
    match client.liked_videos().await {
        Ok(liked) => {
            report.liked = liked.len();
            cache.run(move |c| c.replace_liked(&liked)).await?;
        }
        Err(e) if is_fatal(&e) => return Err(e.into()),
        Err(e) => report.failed.push((super::RESOURCE_LIKED.to_owned(), e.to_string())),
    }

    check(cancel)?;
    match client.subscriptions().await {
        Ok(channels) => {
            report.subscriptions = channels.len();
            cache.run(move |c| c.replace_subscriptions(&channels)).await?;
        }
        Err(e) if is_fatal(&e) => return Err(e.into()),
        Err(e) => report.failed.push((super::RESOURCE_SUBSCRIPTIONS.to_owned(), e.to_string())),
    }

    Ok(report)
}
