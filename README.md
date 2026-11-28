# Sleepy Player 2

A small, fast desktop YouTube music player written in Rust. The UI is
[egui](https://github.com/emilk/egui) (eframe), playback is local via
[rodio](https://github.com/RustAudio/rodio), and search and audio downloads go
through [yt-dlp](https://github.com/yt-dlp/yt-dlp).

## Features

- Search YouTube or SoundCloud, or paste a video, track or playlist URL (see [SoundCloud](#soundcloud))
- Play a result (queues the whole result list from that point) or add it to the queue
- Play/pause, previous/next, seek, volume, a queue panel, album art
- Library sidebar with your playlists and liked songs, a **Music only** filter, and a ♥ to like songs
- **Video:** watch a song's video in its own window and pick the picture quality
- **Customizable layout:** dock, float, resize, hide and save panels (see [Layout](#layout))
- **Themes** and lots of small animations (see [Themes](#themes))
- Drag songs onto *Up next* to queue them; drag queue rows to reorder
- **Media keys:** play/pause, next, previous and stop on your keyboard work even when the window is in the background (see [Media keys](#media-keys))
- Keyboard shortcuts (press **F1** in the app)
- The next track is downloaded in the background while the current one plays
- Downloaded audio is cached, so replaying a track starts instantly

## Requirements

- Rust 1.88+ (edition 2024)
- `yt-dlp` on your `PATH` (or set the `YTDLP` environment variable to its path)
- Linux only: ALSA development headers (`sudo apt install libasound2-dev`)

Audio is requested in AAC/m4a (YouTube's 128 kbps stream) with mp3 as a fallback,
so no ffmpeg is needed for playback. **Watching video needs `ffmpeg` on your `PATH`**
(or set `FFMPEG`); nothing else does.

## Build and run

```sh
cargo run --release
```

### On a Mac

Sleepy Player runs on macOS 11 or later, on Apple silicon and Intel. You need the tools once:

```sh
xcode-select --install                       # compiler tools
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
brew install yt-dlp ffmpeg                   # ffmpeg is only for video
```

Then either `cargo run --release`, or make a real app and installer:

```sh
packaging/macos/bundle.sh              # for this Mac
packaging/macos/bundle.sh --universal  # Apple silicon and Intel in one app
```

That creates `target/macos/Sleepy Player.app` and a `.dmg`. Drag the app to Applications. The app
is not signed with an Apple developer certificate, so on another Mac the first launch needs
**right-click, Open** (or `xattr -cr "/Applications/Sleepy Player.app"`). An app opened from
Finder does not see your shell's `PATH`, so the app also looks in `/opt/homebrew/bin` and
`/usr/local/bin` for `yt-dlp` and `ffmpeg`. Differences from Windows and Linux: shortcuts use
**⌘** where they use Ctrl, settings live in `~/Library/Application Support/ytmusic`, the cache in
`~/Library/Caches/ytmusic`, and tokens in the Keychain. The play/pause, next and previous keys
control the player through the macOS media controls.

The `.github/workflows/build.yml` workflow builds the macOS `.dmg`, a Windows `.exe` and a Linux
binary on GitHub's own machines (Actions tab, or push a tag such as `v0.1.0` to attach them to a
release).

### Android and Android Auto

`android/` holds a separate Android app (Kotlin, Jetpack Compose) with an **Android Auto** media entry for
the car's screen. See `android/README.md` for how to build it, set up Google sign-in for it and try it
in a car or the Desktop Head Unit.

### iOS

There is no iPhone or iPad version. Apps on iOS cannot start other programs, and this app plays
music by running `yt-dlp` and `ffmpeg`; the desktop interface is also built for a mouse. See
`docs/ARCHITECTURE.md` for what an iOS app would need.

The program is `sleepy-player` (`sleepy-player.exe` on Windows). The folders it keeps your
sign-in, library cache, settings and themes in are still named `ytmusic`, so nothing is lost
by the rename.

## Notes

- Audio is cached in your OS cache directory under `ytmusic/`. Nothing evicts it
  yet, so delete that folder to reclaim space.
- YouTube's and SoundCloud's terms of service restrict downloading and streaming content
  outside their official apps. This player is intended for personal use; use it with that in
  mind.

## Google account, library and cache (`ytmusic_core`)

The `ytmusic_core` library (in `src/`) adds Google sign-in and a local mirror of
your YouTube library, and the app has a **Library** sidebar on the left that uses it.
Tracks you open there are played by the same yt-dlp player as search results. See
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design.

- **Sign-in:** OAuth 2.0 loopback flow with PKCE, automatic token refresh, tokens
  stored in the OS keyring (Secret Service / Windows Credential Manager) with a
  `0600` file fallback.
- **Library:** playlists you created, liked songs, subscriptions and search via the
  official YouTube Data API v3. Videos known not to be music are hidden by default.
- **Liking:** the ♥ on a song likes or unlikes it on YouTube (`videos.rate`).
- **Cache:** SQLite, so the library loads instantly and offline.
- **Player core:** queue, repeat modes, 80 % prefetch trigger and an async worker
  driven by `tokio::sync::mpsc` channels. Audio output plugs in through the
  `PlaybackBackend` trait.

### Using it in the app

1. Create a Google OAuth client ID (steps below) and start the app with
   `cargo run --release`.
2. If no client ID is configured, the sidebar shows a setup form. Paste the client
   ID and secret and click **Save**. They are stored in `config.json` in your config
   directory (`%APPDATA%\ytmusic` on Windows, `~/.config/ytmusic` on Linux).
   Alternatively set `YTMUSIC_CLIENT_ID` and `YTMUSIC_CLIENT_SECRET` before launching;
   these take precedence over the file.
3. Click **Sign in with Google** and approve in the browser. The first sync starts
   automatically; later launches re-sync only if the last sync is over 30 minutes old.
   **Sync now** forces one.
4. Click **Liked songs** or a playlist to list its tracks. Click a row to play it (the
   whole list is queued from there), **+** to queue it, **♥** to like it. Choose **My
   library** next to the search box to search your synced songs offline.
   **Music only** (on by default) hides videos YouTube categorizes as non-music, such as
   podcasts and vlogs; turn it off if a song is missing.
5. **Sign out** revokes the grant at Google and deletes the offline copy of your library.

#### Liking songs

Liking writes to your account, so the app asks for the broader
`https://www.googleapis.com/auth/youtube` permission instead of `youtube.readonly`.

- Add that scope under **Data Access** in your Google Cloud project.
- If you signed in with an older version of the app, the sidebar says "Liking is off".
  **Sign out** and **sign in again** once to grant it.
- Each like or unlike costs 51 of your 10,000 daily API quota units: 50 for the change and
  1 to ask YouTube afterwards whether it really took effect.
- **Known limit:** a like made here lands in YouTube's *Liked videos*
  (youtube.com/playlist?list=LL), but YouTube Music's own *Liked Music* list does not
  always take it, and the public API has no way to add to that list. Unliking here
  removes a song from both, so if you want it back in Liked Music, right-click the song,
  choose **Open in YouTube Music**, and tap 👍 there.
- Phones cache the list, so pull down to refresh after a change.
- Liking is optimistic: the heart changes at once and is put back, with a message, if
  YouTube rejects the request.

The client secret in `config.json` is stored as plain text (file mode `0600` on Linux);
Google does not treat it as confidential for desktop apps.

### Try the library without the UI

1. In the [Google Cloud Console](https://console.cloud.google.com/) create a project
   and enable **YouTube Data API v3**.
2. Configure the OAuth consent screen, add your account as a test user, and under
   **Data Access** add the `https://www.googleapis.com/auth/youtube` scope.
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
is the liked-videos playlist, restricted to the Music category while **Music only** is
on, since YouTube Music's own "Liked Music" list is not exposed. The client does not use
YouTube Music's private InnerTube endpoints; see the architecture notes for why.

### Trying the UI without a Google account

`examples/seed_demo.rs` fills a library cache with made-up songs:

```sh
cargo run --example seed_demo -- /path/to/library.db
```

Point the app at it by launching with `XDG_CACHE_HOME` set to a directory containing
`ytmusic/library.db` (Linux). Album art comes from `https://i.ytimg.com/vi/<id>/mqdefault.jpg`;
set `YTMUSIC_THUMBNAIL_BASE` to use another host, for example behind a proxy.

## Windows: no console window, and the app icon

- A **release** build on Windows is a GUI program: double-click `target\release\sleepy-player.exe`
  (or a shortcut to it) and no terminal opens, and `yt-dlp` runs without flashing windows.
  `cargo run --release` is started from a terminal, so that terminal stays open; debug
  builds (`cargo run`) keep the console for log output.
- With no console, a crash would be invisible, so panics are also appended to
  `crash.log` in the cache directory (`%LOCALAPPDATA%\ytmusic\crash.log` on Windows).
- The logo (a sleeping crescent moon cradling a play button) is drawn by `assets/make_icon.py` (needs Pillow). Run `python3 assets/make_icon.py`
  after editing it. The 128 px PNG is the window icon (X11 silently drops 256 px icons);
  `assets/icon.ico` (16 to 256 px) is embedded in the `.exe` by `build.rs` using the
  `winresource` crate, which needs the Windows SDK resource compiler (`rc.exe`, installed with
  the MSVC build tools). If it is missing the build still succeeds and warns, and only the
  `.exe` file's own icon is missing.

## SoundCloud

The search box has a source menu: **YouTube**, **SoundCloud** and **My library**. Pick SoundCloud to
search it, or paste a SoundCloud track or set link into the box; yt-dlp fetches the audio like it
does for YouTube, and no account is needed. Songs from both sites mix freely in the song list and
the queue, and a SoundCloud row says so under its title.

The heart works on SoundCloud songs too. YouTube likes go to your YouTube account, but SoundCloud
songs have no account behind them in this app, so their likes are kept in the app itself
(`liked-local.json` in the config folder) and listed under **Liked songs**, mixed with your YouTube
likes in the order you liked them, newest first. Liking a song, from search results or anywhere
else, opens **Liked songs** with it on top. The list is there even when you are not signed in to
Google. Unliking removes a song from it. YouTube does not say when you liked the songs you liked
before you started using this app, so those stay together below the ones the app has dates for. The video window only shows YouTube videos.

## Layout

The window is made of five panels: **Library**, **Songs**, **Up next**, **Player** and **Video**.
Hover the top edge of any panel to reveal its handle, which sits at the top **right**:

- **Drag the handle** to carry the panel. Drop it on an edge zone (left, right, top, bottom or
  center) to dock it there, or anywhere else to leave it floating as a window.
- **Floating windows** can be dragged by their title bar and resized from any edge or corner.
  Double-click a handle to switch between docked and floating.
- The **⋯** menu on the handle docks the panel to a chosen side, floats it, or hides it.
- The **Layout** button in the top bar shows and hides panels, applies a preset (Classic, Focus,
  Mirrored, Floating), saves your arrangement under a name, locks the layout so nothing is moved
  by accident, or resets it.

Docked side panels can be resized by dragging their inner edge. The arrangement is saved in
`settings.json`, so it is there next time. The player bar rearranges itself into a stack when it
is narrow or tall.

## Media keys

The keyboard's play/pause, next, previous and stop keys control the player from anywhere, and the
song shows up in the operating system's own now-playing tile with its title, channel, cover and
position. On Windows this is the System Media Transport Controls (the volume flyout and lock
screen); on Linux it is MPRIS over the D-Bus session bus, so it also works with GNOME and KDE
panels, `playerctl` and phone-link apps. Without a session bus the app runs normally and the
shortcuts window (F1) says the media keys are unavailable.

## Video

Click **Video** (or press **V**) to open the video window, which starts as a floating window you
can dock anywhere. When it is open and the song has a picture, the app downloads the
picture-only stream with yt-dlp, decodes it with ffmpeg and shows each frame in step with the
audio, which stays the clock: seeking, pausing and track changes carry over to the picture.
Click the picture to play or pause.

Use the **Quality** menu in the window to choose from the sizes that video actually offers
(144p up to 4K, or *Auto*, which prefers 720p; vertical videos are named by their short side, so a
vertical 1080x1920 video is 1080p). Pictures with a side over 1280 px are scaled down while
decoding, and playback is capped at 30 fps, to keep it light. Nothing is downloaded while the
window is closed, and each quality is cached separately next to the audio.

## Themes

Click **Theme** in the top bar. The app ships with Midnight, Daylight, Ocean, Aurora, Sunset,
Graphite and Neon; switching fades between them. Choose **New theme** or **Duplicate** to
make your own, edit any of the ten colors with live preview, and **Save**. Custom themes are
JSON files in the `themes` folder of your config directory (`%APPDATA%\ytmusic\themes` on
Windows), so you can also edit or share them by hand. **Copy JSON** and **Import a theme**
move a theme through the clipboard. A minimal file looks like this (`danger`, `success`
and `dark` are optional):

```json
{ "name": "Mint", "dark": true,
  "colors": { "bg": "#0b1512", "panel": "#101d19", "surface": "#162824", "surface_hover": "#1e3630",
              "stroke": "#25423b", "text": "#eafaf3", "text_dim": "#8fb5a8", "accent": "#4df0b0" } }
```

The selected theme and the animations switch are saved in `settings.json` next to it.

