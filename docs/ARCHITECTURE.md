# Architecture

## Module tree

```
src/
  lib.rs            crate `ytmusic_core`
  models.rs         Playlist, Track, Channel, Privacy
  config.rs         GoogleConfig: client ID/secret from the environment or config.json
  library.rs        Library: GUI-free controller (auth state, sync, cache reads, sign-out)
  auth/
    mod.rs          AuthError, Google Cloud setup checklist
    oauth.rs        OAuthConfig, OAuthClient (auth URL, code exchange, refresh, revoke), TokenSet
    pkce.rs         PKCE verifier / S256 challenge, random state
    loopback.rs     one-shot 127.0.0.1 listener for the redirect
    flow.rs         login(): bind -> consent URL -> wait for code -> exchange
    store.rs        TokenStore: KeyringStore, FileStore (0600), MemoryStore, FallbackStore
    token.rs        TokenManager: lazy load, refresh before expiry, single-flight, sign-out
  api/
    mod.rs          YtMusicClient, ApiError (quota, 401 retry, backoff, pagination)
    parse.rs        Data API wire types -> models, ISO 8601 durations
  cache/
    mod.rs          Cache (SQLite, versioned schema), CacheHandle (async wrapper)
    sync.rs         sync_library(): API -> cache with per-resource failure isolation
  player/
    mod.rs          PlaybackBackend trait, Command / Event, spawn()
    queue.rs        Queue with repeat modes
    prefetch.rs     PrefetchTrigger (80 % rule)
    worker.rs       the worker loop
  main.rs, app.rs, audio.rs, ytdlp.rs    egui + yt-dlp player; app.rs hosts the library
  library_ui.rs     the Library sidebar (draws Library state, forwards clicks)
  theme.rs          palettes, custom themes (JSON), cross-fade, global egui styling
  theme_ui.rs       the Themes window
  settings.rs       settings.json: theme, animations, video quality, layouts (debounced save)
  anim.rs, fx.rs, toast.rs   motion helpers, particle effects, notifications
  layout.rs         panel layout model and geometry (pure, unit tested)
  app/dock.rs       dock host: docked/floating panels, drag state machine, layout menu
  app/queue_ops.rs  inserting and reordering the queue
  local_likes.rs    liked SoundCloud songs, kept in the app's own file
  media_keys.rs     OS media keys and now-playing tile (souvlaki: SMTC / MPRIS)
  video.rs          ffmpeg decoder thread, frame pacing, VideoPlayer state machine
  widgets.rs        shape-drawn icons, song/queue rows, nav items, toggle switch
  thumbs.rs         album-art downloader: fetch, center-crop, cache as textures
examples/login_sync.rs                   sign in, sync, print the cache
```

## Authentication

```
app                    browser                 Google
 | bind 127.0.0.1:0       |                       |
 | open consent URL ----->| (client_id, S256 challenge, state, offline) ->|
 |                        |<----------- redirect to 127.0.0.1:port/callback?code&state
 |<-- GET /callback ------|                       |
 | POST /token (code + code_verifier) ----------->|
 |<-------------------- access + refresh token ---|
```

- The listener only accepts `GET /callback` with the expected `state` and a
  `Host` header of `127.0.0.1:<port>`; anything else gets a 404 and is ignored,
  so a stray request cannot abort or hijack the sign-in.
- `TokenManager::access_token()` refreshes 60 s before expiry. All refreshes take
  one lock, so concurrent callers cause a single request. The API client calls
  `refresh_after_rejection` after a 401, which reuses a token another task has
  already renewed.
- `invalid_grant` on refresh clears the stored tokens and returns
  `AuthError::ReauthRequired`. Network errors keep them.
- The default scope is `youtube` (read and write) so songs can be liked. `TokenManager::can_rate`
  checks the saved token's granted scopes; sign-ins from before that scope was requested
  are read-only and must be repeated once.
- Apps in "Testing" status get refresh tokens that expire after 7 days. Publish the
  consent screen to avoid that.
- The token file is protected by permissions only (not encrypted). The OS keyring is
  preferred when available.

## Library data

`YtMusicClient` uses the official YouTube Data API v3 (`https://www.googleapis.com/youtube/v3`).

| Call | Endpoint | Quota |
|---|---|---|
| `my_playlists` | `playlists?mine=true` | 1 per 50 |
| `playlist_tracks` | `playlistItems` + `videos` (durations, category) | ~2 per 50 |
| `liked_videos` / `liked_music` | `channels` -> likes playlist -> `playlistItems` + `videos` | ~2 per 50 |
| `subscriptions` | `subscriptions?mine=true` | 1 per 50 |
| `rate` (like / unlike) | `videos/rate` (POST), then `videos/getRating` to confirm | 51 |
| `search_music` | `search` + `videos` | 101 |

The default daily quota is 10,000 units. Quota errors are reported as
`ApiError::QuotaExceeded` and are never retried.

### Not available, and why InnerTube is not used

The Data API does not expose watch history, playlists saved from other people,
saved albums, YouTube Music mixes or radio. The only way to get them is YouTube
Music's private "InnerTube" endpoints with a signed-in account (a cookie-derived
`SAPISIDHASH` header or an impersonated client token). Those endpoints are not a
public interface, using them from a third-party client violates Google's terms and
puts the account at risk, and they change without notice. This project does not
implement that path. Stream URLs are likewise out of scope: the player core never
asks YouTube for audio itself.

## Library controller and UI

`library::Library` is the only thing the UI talks to. It owns the auth state
(`Unconfigured`, `Checking`, `SignedOut`, `SigningIn`, `SignedIn`), the sync state, a
`Snapshot` of the cached library and the current view. The UI calls its actions
(`sign_in`, `sync`, `open_playlist`, `search`, ...) and calls `poll()` once per frame,
which applies finished background work and returns `LibraryEvent`s
(`ShowTracks`, `Cleared`). Slow work runs on a Tokio runtime owned by the app; a
repaint callback wakes egui when results arrive.

- The cached library is shown immediately, signed in or not.
- **Music only** (default on) filters every list, search and count in SQL to videos whose
  category is Music or not yet known. `set_music_only` refreshes the open list.
- `set_liked` updates the heart at once, calls `videos/rate`, asks `videos/getRating` whether
  YouTube really applied it (the API answers 204 either way), then records the change in
  the cache; on failure, or if the rating did not change, the heart is restored and the
  reason shown. A read-only token
  gets an explanation instead of a request.
- At startup a signed-in library is re-synced only if the last sync is over 30
  minutes old, to spare the daily quota.
- If a sync discovers the sign-in has expired, the state returns to `SignedOut`.
- Sign-out waits for any running sync, revokes the grant, deletes the stored token and
  wipes the cache, so nothing can be written back after the wipe.
- The browser opener is injectable, which lets the tests run the whole OAuth round
  trip (consent URL, loopback redirect, code exchange, first sync) without a browser.

Library tracks are converted to the player's own `Track` type and queued like search
results, so they play through the existing yt-dlp path. The new `player` module is not
used by the app yet.

## Interface

The window follows YouTube Music's layout: the library on the left, the song list in the
middle, "Up next" on the right and a player bar along the bottom. Everything is drawn by
the app itself. Icons (play, pause, skip, heart, plus, close) are painted from shapes, so
they look identical on every platform. Heart outlines are stroked as separate segments
with round joints because egui's path stroke spikes at sharp corners. Song lists are
virtualized, so playlists with thousands of tracks stay smooth. Album art is fetched in
the background (at most six downloads at once), center-cropped to a square and cached
as textures; the cache is cleared when it passes 500 entries.

### Layout engine

`layout.rs` is pure data and geometry: each `PanelId` has a `PanelState` (dock side, floating,
visible, size, float rectangle), `Layout::sanitize` repairs anything read from disk, and
`dock_zone_at` / `clamp_float` / `resize` are plain functions with tests. `app/dock.rs` draws
it. Dragging is driven by the global pointer state rather than one widget, so a panel can leave
its dock and carry on as a floating window in the same gesture. egui remembers panel sizes by
id, so ids include a `generation` counter that is bumped when the layout is replaced from
outside (presets, reset); otherwise egui would keep the old sizes.

### Sources and likes

A playable `Track` carries a `Source`. Its `id` is unique across sources (a YouTube video id as is,
`sc-<id>` for SoundCloud) and doubles as the cached audio file's name, so the download map,
thumbnails and queue need no special cases. `ytdlp::fetch_audio` branches on the source: YouTube
downloads the video's audio, SoundCloud downloads from the track page.

Likes follow the source too. YouTube likes go through `Library::set_liked` to the account. SoundCloud
has no account in the app, so `LocalLikes` keeps the whole `Track` (title, cover, page address and
`liked_at`) in `liked-local.json`, written atomically on every change; files from before `liked_at`
existed are dated by the file's modification time.

To list both kinds in one order, every like needs a time. The cache's `liked_tracks` table has a
`liked_at` column (schema version 2, added by an in-place migration): a like made in the app is dated
now; in a sync, a like seen for the first time is dated now, except in the very first sync, where
nothing is known and they all count as 0 and keep the API's order; known likes keep their time. The
library snapshot exposes `liked_at`, and `liked_list` sorts the YouTube and SoundCloud likes together
by it (stably, so the undated ones stay in order at the bottom). Clicking a heart that newly likes a
song opens "Liked songs"; while it is open, `follow_likes` adds a new like on top at once and removes
an unliked one, or a like YouTube turned down, without reloading.

### Media keys

`media_keys.rs` wraps souvlaki. OS events arrive on a library thread, are translated to a small
`MediaCommand` enum (pure, tested) and sent to the UI thread over a channel that also wakes egui;
`Sync::plan` decides what to tell the OS so metadata and playback state are only pushed when they
change or on a seek, because the OS extrapolates the position itself.

### Video

`VideoPlayer` is told each frame which song is wanted (only when the window is open) and the
audio position. It looks up the available heights (`yt-dlp -J`), downloads one picture-only
stream, and runs `ffmpeg -ss <pos> ... -f rawvideo -pix_fmt rgba -` on a worker thread that
feeds a small bounded channel, so decoding pauses when the buffer is full. The UI thread takes
the newest frame whose timestamp is not later than the audio clock and skips late ones. A seek or
track load restarts the decoder at the new position; changing quality keeps the old picture up
until the first new frame arrives. Qualities are named by the short side of the picture
(`VideoFormat::quality`), so vertical and wide videos share one menu.

## Platforms

Windows, Linux and macOS share all of the code; the differences are small and listed here.

- **Paths:** `dirs` gives each system's own config and cache folders (`%APPDATA%`, `~/.config`,
  `~/Library/Application Support`).
- **Tokens:** the OS credential store (Windows Credential Manager, Secret Service, macOS Keychain) with
  a 0600 file fallback; the `keyring` crate's default features cover all three.
- **Media keys:** souvlaki uses SMTC on Windows, MPRIS on Linux and the media remote commands on macOS.
- **Shortcuts:** egui's `Modifiers::COMMAND` is Ctrl on Windows and Linux and ⌘ on macOS.
- **Helper programs:** `ytdlp::tool_path` adds Homebrew's folders to `PATH` on macOS for `yt-dlp` and
  `ffmpeg`, because an app started from Finder has a bare `PATH`.
- **Packaging:** `build.rs` embeds the icon in the Windows `.exe`; `packaging/macos/bundle.sh` makes the
  `.app` (icon from `assets/icon.icns`, `Info.plist`) and a `.dmg`; `.github/workflows/build.yml` runs
  both on GitHub's runners.

### Android and Android Auto

`android/` is a separate Gradle project. It cannot share the Rust code (phones cannot start `yt-dlp` or
`ffmpeg`), so its logic is a Kotlin port of the parts that matter, kept in `android/core` (plain JVM, tested
anywhere): the YouTube Data API client, yt-dlp output parsing, the local SoundCloud likes, the like-time
bookkeeping and the same "Liked songs" ordering rules as the desktop app. `android/app` adds Android:
Google sign-in through Play services' `AuthorizationClient` (no secret or redirect: Google recognizes the app
by package and signing key), yt-dlp through the youtubedl-android library, and the player.

The player is a Media3 `MediaLibraryService`, so one component serves the phone's screens, the media
notification, Bluetooth buttons and Android Auto. A queued song carries only its id in a `sleepy://` address;
a `ResolvingDataSource` finds the audio when the player reaches it, downloading it with yt-dlp first, using the
`TrackRegistry` to turn the id back into a source and page address. Android Auto browses the service's tree
(Liked songs, Playlists, search) and sends only the id of the song picked, so `onSetMediaItems` queues the rest
of the list it came from. Starting is fast because nothing is downloaded first: `YtDlp.streamInfo` runs `yt-dlp -J` with one audio format chosen and `YtDlpJson.parseStream` takes the direct https address and its headers from the output (playlist formats such as HLS are refused, and those songs are downloaded instead). `StreamResolver` runs these lookups on a small pool, remembers each for five hours, never asks twice for a song already being looked up, and is fed the chosen song and the next two as soon as a list is played and the next two again on every track change. The resolver sits inside a `CacheDataSource` over a 1 GB `SimpleCache` keyed by song id, so the lookup only happens on a cache miss. A stream error makes the player fall back, once, to downloading that song. The manifest's `automotive_app_desc` declaring `media` is what makes the app appear.

### Why there is no iOS version

Three things stop a port: iOS does not let an app launch other programs, and playback and search here
are `yt-dlp` and `ffmpeg` processes; the interface is built for a mouse, keyboard and floating windows;
and Apple's rules restrict apps that download YouTube audio outside YouTube's own player. The parts
that would carry over are in `ytmusic_core` (Google sign-in, library sync, likes, the SQLite cache),
which is plain HTTP and SQLite. An iOS app would use that core with a phone interface and play through
YouTube's official embedded player. It has to be built with Xcode on a Mac.

## Cache

SQLite (`rusqlite`, bundled), WAL mode, schema version in `PRAGMA user_version`
(a database from a newer build is refused instead of corrupted).

```
playlists(id, title, description, thumbnail_url, item_count, privacy, sort_order)
tracks(video_id, title, artist, duration_ms, thumbnail_url, category_id)
playlist_tracks(playlist_id -> playlists ON DELETE CASCADE, position, video_id -> tracks)
liked_tracks(position, video_id -> tracks)
subscriptions(position, id, title, thumbnail_url)
sync_state(resource, synced_at)
```

Writes are one transaction per resource and orphaned tracks are pruned in the same
transaction. If one playlist fails to sync, its previous contents stay. Likes made in the app are written to the
cache (`add_liked`, `remove_liked`) so lists are right before the next sync. Library
search (`Cache::search_tracks`) is offline and requires every word to match title or
artist; `LIKE` wildcards in the query are escaped.

## Player

`player::spawn` starts a worker thread with a current-thread Tokio runtime and
returns a `Player { handle, events, thread }`. The UI sends `Command`s through the
cloneable `PlayerHandle` (non-blocking, usable from an egui frame) and drains
`Event`s from a `tokio::sync::mpsc::Receiver`. A `CancellationToken` stops the
worker and drops the backend.

**Prefetch.** Every tick (250 ms by default) the worker asks `PrefetchTrigger`
whether the current track passed 80 % of its duration. If so it calls
`PlaybackBackend::prefetch(next)` exactly once for that (current, next) pair and
emits `Event::Prefetching`. Gapless output needs a backend that buffers or decodes
the next track on that signal and starts it instantly on `load`.

**Failure handling.** A track that fails to load is reported as `Event::Error` and
skipped; if every track fails in a row, playback stops rather than looping.

### The remaining seam: a `PlaybackBackend`

No audio backend is wired up yet. Where the audio comes from is a decision for the
application, and it has to be one the terms of service allow.

## OS integration and presence (design, not yet built)

Both attach to the player's `Event` stream and `PlayerHandle`; neither needs changes
to the player core.

- **Media keys / now playing.** Use the `souvlaki` crate (MPRIS on Linux, SMTC on
  Windows). Create the controls on the UI thread, forward its callbacks
  (`Play`, `Pause`, `Toggle`, `Next`, `Previous`, `SetPosition`) as `Command`s, and
  push `TrackChanged`, `State` and throttled `Progress` events back as metadata and
  playback status. On Linux, enable the crate's `zbus` backend to avoid `libdbus`.
  Desktop notifications can use `notify-rust` on `TrackChanged`.
- **Discord Rich Presence.** Optional, off by default. Use `discord-rich-presence`
  in a small task that reads `TrackChanged` / `State` and sets the activity
  (title, artist, start timestamp). It must treat "Discord not running" as normal
  and retry quietly.
