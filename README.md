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
