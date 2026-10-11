# YT Music

A small, fast desktop YouTube music player written in Rust. The UI is
[egui](https://github.com/emilk/egui) (eframe), playback is local via
[rodio](https://github.com/RustAudio/rodio), and search and audio downloads go
through [yt-dlp](https://github.com/yt-dlp/yt-dlp).

## Features

- Search YouTube, or paste a video or playlist URL
- Play a result (queues the whole result list from that point) or add it to the queue
- Play/pause, previous/next, seek, volume, queue panel
- Space toggles play/pause (when the search box is not focused)
- The next track is downloaded in the background while the current one plays
- Downloaded audio is cached, so replaying a track starts instantly

## Requirements

- Rust 1.88+ (edition 2024)
- `yt-dlp` on your `PATH` (or set the `YTDLP` environment variable to its path)
- Linux only: ALSA development headers (`sudo apt install libasound2-dev`)

Audio is requested in AAC/m4a (YouTube's 128 kbps stream) with mp3 as a fallback,
so no ffmpeg is needed for playback.

## Build and run

```sh
cargo run --release
```

## Notes

- Audio is cached in your OS cache directory under `ytmusic/`. Nothing evicts it
  yet, so delete that folder to reclaim space.
- YouTube's terms of service restrict downloading and streaming content outside
  the official app. This player is intended for personal use; use it with that in
  mind.

## Google account, library and cache (`ytmusic_core`)

The `ytmusic_core` library (in `src/`) adds Google sign-in and a local mirror of
your YouTube library. It is separate from the yt-dlp player above and is not wired
into the UI yet. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design.

- **Sign-in:** OAuth 2.0 loopback flow with PKCE, automatic token refresh, tokens
  stored in the OS keyring (Secret Service / Windows Credential Manager) with a
  `0600` file fallback.
- **Library:** playlists you created, liked videos, subscriptions and search via the
  official YouTube Data API v3.
- **Cache:** SQLite, so the library loads instantly and offline.
- **Player core:** queue, repeat modes, 80 % prefetch trigger and an async worker
  driven by `tokio::sync::mpsc` channels. Audio output plugs in through the
  `PlaybackBackend` trait.

### Try it

1. In the [Google Cloud Console](https://console.cloud.google.com/) create a project
   and enable **YouTube Data API v3**.
2. Configure the OAuth consent screen and add your account as a test user.
3. Create an **OAuth client ID** of type **Desktop app**.
4. Run:

```sh
YTMUSIC_CLIENT_ID=<id>.apps.googleusercontent.com \
YTMUSIC_CLIENT_SECRET=<secret> \
cargo run --example login_sync
```

Build without the OS keyring (file storage only) using
`cargo build --no-default-features`.

### What the official API cannot do

Watch history, playlists saved from other people, saved albums, YouTube Music mixes
and song/artist radio are not available through the YouTube Data API. "Liked songs"
is the liked-videos playlist filtered to the Music category. The client does not use
YouTube Music's private InnerTube endpoints; see the architecture notes for why.

