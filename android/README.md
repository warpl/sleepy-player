# Sleepy Player for Android

The phone version of Sleepy Player, with **Android Auto**: the same library, likes and search,
playing through a media service so the notification, the lock screen, Bluetooth buttons and the car
screen all control it.

It is a separate Kotlin app, not the desktop program recompiled: phones cannot run the `yt-dlp` and
`ffmpeg` programs the desktop app starts, so this one bundles yt-dlp as a library
([youtubedl-android](https://github.com/yausername/youtubedl-android)).

| Where | What |
| --- | --- |
| `core/` | Plain Kotlin, no Android: the YouTube Data API client, yt-dlp output parsing, local likes, the "Liked songs" ordering. Its tests run anywhere (`./gradlew :core:test`). |
| `app/` | The Android app: Google sign-in, yt-dlp, the playback service and Android Auto browse tree, and the screens (Jetpack Compose). |

**Status:** `core` is built and tested (27 tests). `app` was written without an Android SDK to compile
it, so the first build on your computer may show a few compile errors to fix. Send them to me.

## What it does

- **Library:** your YouTube likes and playlists, after signing in with Google. Accounts without a
  YouTube channel work too. The **Music only** switch hides videos known not to be music (vlogs, talks),
  in the lists here and in the car; it is on by default, as on the desktop.
- **Search:** YouTube or SoundCloud, or paste a link. Tap a song to play it (the rest of the list is
  queued); the first play of a song downloads it with yt-dlp, which takes a few seconds.
- **Likes:** the heart likes a YouTube song on your account and keeps a SoundCloud song in the app.
  **Liked songs** mixes both, newest first, and opens right after you like something (like the
  desktop app).
- **Player:** a mini player, a full player (seek, previous/next, like, **shuffle** and **repeat** off, all or
  one song, both remembered), and a media notification. The ⋮ menu on a song has **Play next** and
  **Add to queue**.
- **Fast start:** a song does not wait for a download. yt-dlp finds the song's direct audio address
  and the player streams from it, so playing starts as soon as that is found (about a second or two,
  most of it yt-dlp starting up). The next two songs of the queue are looked up while the current one
  plays, so they start without a wait. What is played is also kept on disk (up to 1 GB, oldest dropped
  first), so a song heard before starts at once and needs neither yt-dlp nor the network. If a stream
  is ever refused, the player quietly downloads that song first and plays from the file.
- **Android Auto:** a **Sleepy Player** entry in the car's media apps, with *Liked songs*, *Playlists*
  and voice search ("play ... on Sleepy Player").
- **Update yt-dlp** (Library tab): YouTube changes break yt-dlp every few weeks; this fetches the newest.

Not here: the video window, themes, and the dockable layout of the desktop app.

## Build it on your computer

1. Install **Android Studio** (it brings JDK 17 and the Android SDK).
2. **Google sign-in** (once). Use the same Google Cloud project as the desktop app, with
   *YouTube Data API v3* enabled, then:
   - *APIs & Services, OAuth consent screen*: under *Data Access* add the scope
     `https://www.googleapis.com/auth/youtube`, and add your Google account as a test user.
   - *Credentials, Create credentials, OAuth client ID*, type **Android**, package name
     **`app.sleepyplayer`**, and the **SHA-1** of the key that signs the app. For a debug build, get it with
     `./gradlew signingReport` (look for `Variant: debug`, line `SHA1`), or
     `keytool -list -v -keystore ~/.android/debug.keystore -alias androiddebugkey -storepass android -keypass android`.
   - There is no client ID to paste into the app: Google recognizes it by package name and key.
     Signing with a different key (a release build) needs a second Android client with that key's SHA-1.
3. In Android Studio, **Open** this `android/` folder, let Gradle sync, plug in a phone (USB debugging on) and press Run.
   Or build the file: `./gradlew :app:assembleDebug`, which makes `app/build/outputs/apk/debug/app-debug.apk`;
   install it with `adb install -r app/build/outputs/apk/debug/app-debug.apk`.
4. Open the app, tap **Sign in with Google** and accept. Allow notifications when asked.

The repository's GitHub workflow (`.github/workflows/build.yml`) also builds this APK on GitHub's
machines: download **SleepyPlayer-Android** from the Actions tab.

## Try Android Auto

Apps that do not come from the Play Store are hidden in the car unless you allow them:

1. Install **Android Auto** on the phone (built in on Android 10 and later: Settings, Apps, Android Auto).
2. In Android Auto's settings, tap **Version** ten times, then the three dots, **Developer settings**, and
   switch on **Unknown sources**.
3. Plug into the car (or pair it wirelessly). Sleepy Player is in the media apps. **Sign in on the phone first**:
   the car cannot show the Google sign-in screen.

To test without a car, use the **Desktop Head Unit**: in Android Auto's developer settings choose
*Start head unit server*, install "Android Auto Desktop Head Unit Emulator" from Android Studio's SDK Manager
(SDK Tools), run `adb forward tcp:5277 tcp:5277`, and start `desktop-head-unit` from `<sdk>/extras/google/auto/`.

Android Auto limits what a media app may show while driving (lists, no keyboards); that is why browsing
is a short tree and searching is by voice.

## Notes

- The same cautions as the desktop app apply: YouTube's and SoundCloud's terms restrict downloading
  outside their apps. This is for personal use.
- Songs are cached in the app's cache folder (`audio/`); Android may clear it when space is short.
- Google access tokens last about an hour; the app asks Google for a new one by itself.
