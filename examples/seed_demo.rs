//! Fills a library cache with made-up songs, for trying the UI offline.
//!
//! ```text
//! cargo run --example seed_demo -- /path/to/library.db
//! ```

use std::time::Duration;

use ytmusic_core::cache::Cache;
use ytmusic_core::models::{Channel, Playlist, Privacy, Track};

fn track(id: &str, title: &str, artist: &str, secs: u64, category: &str) -> Track {
    Track {
        video_id: id.into(),
        title: title.into(),
        artist: artist.into(),
        duration: Some(Duration::from_secs(secs)),
        thumbnail_url: None,
        category_id: Some(category.into()),
    }
}

fn playlist(id: &str, title: &str, count: u32) -> Playlist {
    Playlist {
        id: id.into(),
        title: title.into(),
        description: String::new(),
        thumbnail_url: None,
        item_count: count,
        privacy: Privacy::Private,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: seed_demo <path to library.db>")?;
    let mut cache = Cache::open(path)?;

    let drive = vec![
        track("d01", "Neon Skyline", "Mira Vale", 214, "10"),
        track("d02", "Paper Lanterns", "The Hollow Pines", 187, "10"),
        track("d03", "Midnight Frequency", "Orbit Kid", 243, "10"),
        track("d04", "A Very Long Song Title That Keeps Going Past The Edge Of The Row", "Artist With A Rather Long Name Too", 301, "10"),
        track("d05", "Glass Harbor", "Mira Vale", 198, "10"),
        track("d06", "Slow Tide", "Juniper & Moss", 256, "10"),
        track("d07", "Static Bloom", "Orbit Kid", 175, "10"),
        track("d08", "Weekly Tech Roundup #42", "Gadget Hour", 1860, "28"),
        track("d09", "Cinder Road", "The Hollow Pines", 232, "10"),
        track("d10", "Afterglow", "Mira Vale", 209, "10"),
    ];
    let focus = vec![
        track("f01", "Deep Work", "Lo-Fi Atlas", 3600, "10"),
        track("f02", "Quiet Rooms", "Juniper & Moss", 280, "10"),
        track("f03", "Rainy Window", "Lo-Fi Atlas", 190, "10"),
    ];
    let liked = vec![drive[0].clone(), drive[2].clone(), focus[1].clone(), drive[7].clone()];

    cache.replace_playlists(&[
        playlist("PLdrive", "Late Night Drive", 10),
        playlist("PLfocus", "Focus & Study", 3),
        playlist("PLempty", "Road Trip 2019 (a playlist with a very long name)", 0),
    ])?;
    cache.replace_playlist_tracks("PLdrive", &drive)?;
    cache.replace_playlist_tracks("PLfocus", &focus)?;
    cache.replace_playlist_tracks("PLempty", &[])?;
    cache.replace_liked(&liked)?;
    cache.replace_subscriptions(&[
        Channel { id: "UC1".into(), title: "Mira Vale".into(), thumbnail_url: None },
        Channel { id: "UC2".into(), title: "Orbit Kid".into(), thumbnail_url: None },
    ])?;
    println!("Seeded demo library.");
    Ok(())
}
