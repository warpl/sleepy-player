//! Signs in with Google, syncs your playlists, likes and subscriptions into
//! the local SQLite cache, then prints what was stored.
//!
//! ```text
//! YTMUSIC_CLIENT_ID=<id>.apps.googleusercontent.com \
//! YTMUSIC_CLIENT_SECRET=<secret> \
//! cargo run --example login_sync
//! ```
//!
//! Create the client ID in the Google Cloud Console as an OAuth client of
//! type "Desktop app" with the YouTube Data API v3 enabled. See the
//! documentation of `ytmusic_core::auth` for the full checklist.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use ytmusic_core::api::YtMusicClient;
use ytmusic_core::auth::{OAuthClient, OAuthConfig, TokenManager, default_store};
use ytmusic_core::cache::{Cache, CacheHandle, RESOURCE_PLAYLISTS, sync_library};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client_id = std::env::var("YTMUSIC_CLIENT_ID")
        .map_err(|_| "set YTMUSIC_CLIENT_ID to your Google OAuth desktop client ID")?;
    let client_secret = std::env::var("YTMUSIC_CLIENT_SECRET").ok();

    let oauth = OAuthClient::new(OAuthConfig::google(client_id, client_secret));
    let tokens = Arc::new(TokenManager::new(oauth, default_store()));

    // Ctrl-C cancels a pending sign-in or sync cleanly.
    let cancel = CancellationToken::new();
    {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            cancel.cancel();
        });
    }

    if tokens.is_signed_in().await {
        println!("Using the saved sign-in.");
    } else {
        tokens
            .sign_in(&cancel, |url| {
                println!("Opening your browser. If nothing happens, open this address yourself:\n\n  {url}\n");
                let _ = webbrowser::open(url.as_str());
            })
            .await?;
        println!("Signed in.");
    }

    let client = YtMusicClient::new(Arc::clone(&tokens));
    let cache = CacheHandle::new(Cache::open(Cache::default_path())?);

    println!("Syncing…");
    let report = sync_library(&client, &cache, &cancel).await?;
    println!(
        "Synced {} playlists ({} tracks), {} liked videos, {} subscriptions.",
        report.playlists, report.tracks, report.liked, report.subscriptions
    );
    for (resource, reason) in &report.failed {
        println!("  could not sync {resource}: {reason}");
    }

    let (playlists, synced_at) = cache.run(|c| Ok((c.playlists()?, c.last_synced(RESOURCE_PLAYLISTS)?))).await?;
    println!("\nCached playlists (last synced at unix time {}):", synced_at.unwrap_or(0));
    for playlist in playlists {
        println!("  {:<40} {} items", playlist.title, playlist.item_count);
    }
    Ok(())
}
