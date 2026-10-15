//! UI state and the playback state machine. Blocking work (yt-dlp) runs on
//! short-lived threads that report back over a channel; the UI thread only
//! ever touches the audio device and state.
//!
//! Layout, like YouTube Music: library on the left, the song list in the
//! middle, the queue on the right, and a player bar along the bottom.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use eframe::egui::{self, Align, Color32, CornerRadius, Frame, Key, Layout, Margin, RichText, Stroke, UiBuilder, vec2};
use rand::seq::SliceRandom;
use ytmusic_core::cache::{Cache, CacheHandle};
use ytmusic_core::config::GoogleConfig;
use ytmusic_core::library::{Auth, Library, LibraryEvent};
use ytmusic_core::models;

use crate::anim;
use crate::audio::Audio;
use crate::fx;
use crate::layout::PanelId;
use crate::library_ui::LibraryPanel;
use crate::local_likes::LocalLikes;
use crate::media_keys::{MediaCommand, MediaKeys, PlayState};
use crate::theme;
use crate::settings::{Settings, SettingsStore};
use crate::theme::{ThemeController, ThemeLibrary};
use crate::theme_ui::ThemeEditor;
use crate::thumbs::Thumbnails;
use crate::toast::{ToastKind, Toasts};
use crate::widgets::{
    self, DragSource, Icon, TrackDrag, ROW_HEIGHT, TrackRowData, format_duration, format_total, heart_button, icon_button, round_play_button, track_row,
};
use crate::video::{self, Status as VideoStatus, VideoPlayer};
use crate::ytdlp::{self, Source, Track};

mod dock;
mod queue_ops;

const SEARCH_LIMIT: usize = 30;
/// The title the library gives its list of liked songs.
const LIKED_TITLE: &str = "Liked songs";
/// Within this many seconds of the start, "previous" goes to the last track
/// instead of restarting the current one, matching most players.
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

const TOP_BAR_HEIGHT: f32 = 60.0;
/// Below this width the player stacks its parts vertically.
const COMPACT_PLAYER_WIDTH: f32 = 640.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SearchSource {
    #[default]
    YouTube,
    SoundCloud,
    Library,
}

impl SearchSource {
    fn label(self) -> &'static str {
        match self {
            Self::YouTube => "YouTube",
            Self::SoundCloud => "SoundCloud",
            Self::Library => "My library",
        }
    }
}

enum Msg {
    SearchDone(Result<Vec<Track>, String>),
    DownloadDone { id: String, result: Result<PathBuf, String> },
}

#[derive(Clone)]
enum Download {
    Pending,
    Ready(PathBuf),
    Failed,
}

/// What the user did in the song list this frame.
enum ListAction {
    Play(usize),
    Enqueue(usize),
    Like(usize, egui::Pos2),
    OpenInMusic(usize),
    CopyLink(usize),
}

pub struct App {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    cache_dir: PathBuf,

    audio: Result<Audio, String>,
    volume: f32,
    /// Seek position in seconds while the user drags the progress bar.
    seek_drag: Option<f32>,

    query: String,
    search_source: SearchSource,
    results: Vec<Track>,
    /// Heading above the results, e.g. a playlist name.
    results_title: String,
    /// Title for the YouTube search in flight.
    pending_title: String,
    results_from_library: bool,
    searching: bool,

    queue: Vec<Track>,
    current: Option<usize>,
    downloads: HashMap<String, Download>,

    status: String,

    library: Library,
    library_panel: LibraryPanel,
    local_likes: LocalLikes,
    /// Songs whose heart was toggled in this session, so the open "Liked songs"
    /// list can follow them (including a like YouTube turned down).
    liked_touched: HashMap<String, Track>,
    thumbs: Thumbnails,
    settings: Settings,
    settings_store: SettingsStore,
    themes: ThemeController,
    theme_editor: ThemeEditor,
    toasts: Toasts,
    dock: dock::DockState,
    shortcuts_open: bool,
    video: VideoPlayer,
    /// Created on the first frame, once the window exists.
    media: Option<MediaKeys>,
    /// The volume to return to when un-muting.
    muted_volume: Option<f32>,
    /// The app logo, shown in the top bar.
    logo: egui::TextureHandle,
    ctx: egui::Context,
    last_library_message: Option<String>,
    /// Bumped whenever the song list is replaced, to replay the entrance animation.
    list_epoch: u64,
    list_epoch_seen: u64,
    list_started: f64,
    /// The cover color the background glow is blending from and toward.
    ambient_from: Color32,
    ambient_to: Color32,
    ambient_started: f64,
    track_changed_at: f64,
    /// Keeps the background runtime alive for the library's async work.
    _runtime: tokio::runtime::Runtime,
}

impl App {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let cache_dir = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("ytmusic");

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("library")
            .enable_all()
            .build()
            .expect("failed to start the background runtime");
        let (cache, cache_note) = open_library_cache();
        let auth = GoogleConfig::load().map(|config| Auth::from_config(&config));
        let thumbs = Thumbnails::new(runtime.handle().clone(), ctx.clone());
        let app_ctx = ctx.clone();
        let settings = Settings::load_from(&Settings::default_path());
        anim::set_motion(settings.animations);
        let themes = ThemeController::new(ThemeLibrary::load(ThemeLibrary::default_dir()), &settings.theme, &ctx);
        let settings_store = SettingsStore::new(Settings::default_path(), &settings);
        let library = Library::new(
            runtime.handle().clone(),
            std::sync::Arc::new(move || ctx.request_repaint()),
            cache,
            auth,
        );

        Self {
            tx,
            rx,
            cache_dir,
            audio: Audio::new(),
            volume: 0.8,
            seek_drag: None,
            query: String::new(),
            search_source: SearchSource::default(),
            results: Vec::new(),
            results_title: String::new(),
            pending_title: String::new(),
            results_from_library: false,
            searching: false,
            queue: Vec::new(),
            current: None,
            downloads: HashMap::new(),
            status: cache_note.unwrap_or_default(),
            library,
            library_panel: LibraryPanel::default(),
            local_likes: LocalLikes::load(),
            liked_touched: HashMap::new(),
            thumbs,
            settings,
            settings_store,
            themes,
            theme_editor: ThemeEditor::default(),
            toasts: Toasts::default(),
            dock: dock::DockState::default(),
            shortcuts_open: false,
            video: VideoPlayer::new(app_ctx.clone()),
            media: None,
            muted_volume: None,
            logo: load_logo(&app_ctx),
            ctx: app_ctx,
            last_library_message: None,
            list_epoch: 0,
            list_epoch_seen: 0,
            list_started: f64::NEG_INFINITY,
            ambient_from: Color32::from_gray(0x40),
            ambient_to: Color32::from_gray(0x40),
            ambient_started: f64::NEG_INFINITY,
            track_changed_at: f64::NEG_INFINITY,
            _runtime: runtime,
        }
    }

    // ---- searching ------------------------------------------------------

    fn start_search(&mut self, ctx: &egui::Context, source: SearchSource) {
        let query = self.query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.searching = true;
        self.pending_title = format!("{}: \"{query}\"", source.label());
        self.status = format!("Searching for \"{query}\"…");

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = match source {
                SearchSource::SoundCloud => ytdlp::search_soundcloud(&query, SEARCH_LIMIT),
                _ => ytdlp::search(&query, SEARCH_LIMIT),
            };
            let _ = tx.send(Msg::SearchDone(result));
            ctx.request_repaint();
        });
    }

    fn submit_search(&mut self, ctx: &egui::Context) {
        match self.search_source {
            SearchSource::YouTube => self.start_search(ctx, SearchSource::YouTube),
            SearchSource::SoundCloud => self.start_search(ctx, SearchSource::SoundCloud),
            SearchSource::Library => self.library.search(&self.query),
        }
    }

    // ---- playback -------------------------------------------------------

    /// Starts downloading `id` unless it is already pending or cached.
    fn ensure_download(&mut self, ctx: &egui::Context, track: &Track) {
        if matches!(self.downloads.get(&track.id), Some(Download::Pending | Download::Ready(_))) {
            return;
        }
        self.downloads.insert(track.id.clone(), Download::Pending);

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let cache_dir = self.cache_dir.clone();
        let track = track.clone();
        std::thread::spawn(move || {
            let result = ytdlp::fetch_audio(&track, &cache_dir);
            let _ = tx.send(Msg::DownloadDone { id: track.id, result });
            ctx.request_repaint();
        });
    }

    fn play_index(&mut self, ctx: &egui::Context, index: usize) {
        let Some(track) = self.queue.get(index).cloned() else {
            return;
        };
        self.current = Some(index);
        self.track_changed_at = ctx.input(|i| i.time);
        self.status.clear();

        // Start fetching the next track while this one plays, so the
        // transition is immediate.
        if let Some(next) = self.queue.get(index + 1).cloned() {
            self.ensure_download(ctx, &next);
        }

        match self.downloads.get(&track.id).cloned() {
            Some(Download::Ready(path)) => self.load(&path),
            Some(Download::Pending) => {
                self.stop_audio();
            }
            Some(Download::Failed) | None => {
                self.stop_audio();
                self.ensure_download(ctx, &track);
            }
        }
    }

    /// Replaces the queue with `tracks` and plays the one at `start`.
    fn play_list(&mut self, ctx: &egui::Context, tracks: Vec<Track>, start: usize) {
        self.queue = tracks;
        self.play_index(ctx, start);
    }

    fn load(&mut self, path: &Path) {
        let volume = self.volume;
        match &mut self.audio {
            Ok(audio) => match audio.load(path) {
                Ok(()) => {
                    audio.set_volume(volume);
                    self.status.clear();
                    self.video.reset();
                }
                Err(e) => self.status = e,
            },
            Err(e) => self.status = e.clone(),
        }
    }

    fn stop_audio(&mut self) {
        if let Ok(audio) = &mut self.audio {
            audio.stop();
        }
    }

    fn current_track(&self) -> Option<&Track> {
        self.current.and_then(|i| self.queue.get(i))
    }

    fn next(&mut self, ctx: &egui::Context) {
        match self.current {
            Some(i) if i + 1 < self.queue.len() => self.play_index(ctx, i + 1),
            _ => {
                self.stop_audio();
                self.current = None;
            }
        }
    }

    fn previous(&mut self, ctx: &egui::Context) {
        let Some(i) = self.current else {
            return;
        };
        let pos = self.audio.as_ref().map(|a| a.position()).unwrap_or_default();
        if pos > RESTART_THRESHOLD || i == 0 {
            if let Ok(audio) = &mut self.audio {
                audio.seek(Duration::ZERO);
            }
        } else {
            self.play_index(ctx, i - 1);
        }
    }

    fn toggle_pause(&mut self) {
        if let Ok(audio) = &mut self.audio && audio.is_loaded() {
            audio.toggle_pause();
        }
    }

    fn seek_at(&mut self, secs: f32) {
        if let Ok(audio) = &mut self.audio {
            audio.seek(Duration::from_secs_f32(secs.max(0.0)));
            self.video.reset();
        }
    }

    fn remove_from_queue(&mut self, index: usize) {
        // The track that is playing stays; removing it would orphan the audio.
        if index >= self.queue.len() || Some(index) == self.current {
            return;
        }
        self.queue.remove(index);
        if let Some(current) = self.current.as_mut() && index < *current {
            *current -= 1;
        }
    }

    /// Likes or unlikes `track`. `origin` is where the heart is on screen: a
    /// like that went through bursts into hearts from there.
    fn toggle_like(&mut self, track: &Track, origin: egui::Pos2) {
        let was_liked = self.is_liked(track);
        match track.source {
            Source::YouTube => self.library.set_liked(into_model(track), !was_liked),
            // No account behind these: the like lives in the app's own list.
            Source::SoundCloud => {
                if let Err(e) = self.local_likes.toggle(track) {
                    self.toasts.push(&self.ctx, ToastKind::Error, format!("Could not save your likes: {e}"));
                }
            }
        }
        let now_liked = self.is_liked(track);
        if !was_liked && now_liked {
            self.like_celebration(track, origin);
        }
        self.liked_touched.insert(track.id.clone(), track.clone());
        if !was_liked && now_liked && !(self.results_title == LIKED_TITLE && self.results_from_library) {
            // Show the new like right away, wherever the heart was clicked.
            self.library.open_liked();
        }
        self.follow_likes_in_open_list();
    }

    fn like_celebration(&mut self, track: &Track, origin: egui::Pos2) {
        fx::burst(&self.ctx, origin, theme::accent());
        self.toasts.push(&self.ctx, ToastKind::Success, format!("Liked \"{}\"", track.title));
    }

    /// Whether `track` is in the user's liked songs.
    fn is_liked(&self, track: &Track) -> bool {
        match track.source {
            Source::YouTube => self.library.is_liked(&track.id),
            Source::SoundCloud => self.local_likes.contains(&track.id),
        }
    }

    /// While "Liked songs" is open, makes it follow the hearts clicked in this
    /// session: a song liked appears on top at once, an unliked one (or a like
    /// YouTube turned down) disappears, without reloading the list.
    fn follow_likes_in_open_list(&mut self) {
        if self.results_title != LIKED_TITLE || !self.results_from_library {
            return;
        }
        let touched: Vec<Track> = self.liked_touched.values().cloned().collect();
        let liked: std::collections::HashSet<String> =
            touched.iter().filter(|t| self.is_liked(t)).map(|t| t.id.clone()).collect();
        follow_likes(&mut self.results, &touched, &liked);
    }

    // ---- background messages -------------------------------------------

    fn show_library_tracks(&mut self, title: String, tracks: Vec<models::Track>) {
        self.searching = false;
        self.status.clear();
        let tracks: Vec<Track> = tracks.into_iter().map(into_playable).collect();
        self.results = if title == LIKED_TITLE {
            liked_list(self.local_likes.tracks(), tracks, |id| self.library.liked_at(id))
        } else {
            tracks
        };
        self.results_title = title;
        self.results_from_library = true;
        self.list_epoch += 1;
    }

    fn drain_library(&mut self) {
        for event in self.library.poll() {
            match event {
                LibraryEvent::ShowTracks { title, tracks } => self.show_library_tracks(title, tracks),
                // Signed out: don't leave the user's playlists on screen.
                LibraryEvent::Cleared => {
                    if self.results_from_library {
                        self.results.clear();
                        self.results_title.clear();
                        self.results_from_library = false;
                    }
                }
            }
        }
    }

    fn drain_messages(&mut self, ctx: &egui::Context) {
        self.drain_library();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::SearchDone(result) => {
                    self.searching = false;
                    match result {
                        Ok(tracks) => {
                            self.status = if tracks.is_empty() {
                                "No results.".to_owned()
                            } else {
                                String::new()
                            };
                            self.results = tracks;
                            self.results_title = std::mem::take(&mut self.pending_title);
                            self.results_from_library = false;
                            self.list_epoch += 1;
                        }
                        Err(e) => {
                            self.status = format!("Search failed: {e}");
                            self.toasts.push(&self.ctx, ToastKind::Error, format!("Search failed: {e}"));
                        }
                    }
                }
                Msg::DownloadDone { id, result } => {
                    let is_current = self.current_track().is_some_and(|t| t.id == id);
                    match result {
                        Ok(path) => {
                            self.downloads.insert(id, Download::Ready(path.clone()));
                            if is_current {
                                self.load(&path);
                            }
                        }
                        Err(e) => {
                            self.downloads.insert(id, Download::Failed);
                            if is_current {
                                self.status = format!("Could not load track: {e}");
                                // Skip past broken tracks instead of stalling.
                                self.next(ctx);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Advances the queue when the current track ends on its own.
    fn auto_advance(&mut self, ctx: &egui::Context) {
        let ended = match &self.audio {
            Ok(audio) => audio.is_loaded() && audio.finished(),
            Err(_) => false,
        };
        if ended {
            self.next(ctx);
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        use egui::Modifiers as M;
        let typing = ctx.egui_wants_keyboard_input();
        let press = |m: M, key: Key| ctx.input_mut(|i| i.consume_key(m, key));

        // These work even while typing in the search box.
        if press(M::COMMAND, Key::F) || (!typing && press(M::NONE, Key::Slash)) {
            ctx.memory_mut(|m| m.request_focus(search_box_id()));
        }
        if press(M::NONE, Key::F1) || (!typing && press(M::SHIFT, Key::Slash)) {
            self.shortcuts_open = !self.shortcuts_open;
        }
        if typing {
            return;
        }

        if press(M::NONE, Key::Space) {
            self.toggle_pause();
        }
        if press(M::COMMAND, Key::ArrowRight) {
            self.next(ctx);
        }
        if press(M::COMMAND, Key::ArrowLeft) {
            self.previous(ctx);
        }
        let skip = if press(M::NONE, Key::ArrowRight) {
            5.0
        } else if press(M::NONE, Key::ArrowLeft) {
            -5.0
        } else {
            0.0
        };
        if skip != 0.0
            && let Ok(audio) = &self.audio
            && audio.is_loaded()
        {
            let length = audio.duration().map_or(f32::MAX, |d| d.as_secs_f32());
            let target = (audio.position().as_secs_f32() + skip).clamp(0.0, length);
            self.seek_at(target);
        }
        if press(M::NONE, Key::ArrowUp) {
            self.set_volume(self.volume + 0.05);
        }
        if press(M::NONE, Key::ArrowDown) {
            self.set_volume(self.volume - 0.05);
        }
        if press(M::NONE, Key::V) {
            self.toggle_video();
        }
        if press(M::NONE, Key::M) {
            match self.muted_volume.take() {
                Some(previous) => self.set_volume(previous),
                None => {
                    self.muted_volume = Some(self.volume);
                    self.set_volume(0.0);
                }
            }
        }
        if press(M::NONE, Key::L)
            && let Some(track) = self.current_track().cloned()
        {
            let screen = ctx.content_rect();
            self.toggle_like(&track, egui::pos2(screen.center().x, screen.bottom() - 60.0));
        }
    }

    /// Acts on the keyboard's media keys and keeps the OS tile up to date.
    fn handle_media_keys(&mut self, ctx: &egui::Context) {
        let Some(media) = &self.media else { return };
        for command in media.poll() {
            self.media_command(ctx, command);
        }
        let (state, position) = match &self.audio {
            Ok(a) if a.is_loaded() && !a.is_paused() => (PlayState::Playing, a.position()),
            Ok(a) if a.is_loaded() => (PlayState::Paused, a.position()),
            // A song that is still downloading is about to play, not stopped.
            _ if self.current_track().is_some_and(|t| matches!(self.downloads.get(&t.id), Some(Download::Pending))) => {
                (PlayState::Paused, Duration::ZERO)
            }
            _ => (PlayState::Stopped, Duration::ZERO),
        };
        let track = self.current_track().cloned();
        if let Some(media) = &mut self.media {
            media.update(track.as_ref(), state, position);
        }
    }

    fn media_command(&mut self, ctx: &egui::Context, command: MediaCommand) {
        let (loaded, paused) = match &self.audio {
            Ok(a) => (a.is_loaded(), a.is_paused()),
            Err(_) => (false, false),
        };
        // Starts the queue when nothing is loaded yet.
        let start = |app: &mut Self| {
            if let Some(i) = app.current.or(if app.queue.is_empty() { None } else { Some(0) }) {
                app.play_index(ctx, i);
            }
        };
        match command {
            MediaCommand::Toggle if loaded => self.toggle_pause(),
            MediaCommand::Play if loaded => {
                if paused {
                    self.toggle_pause();
                }
            }
            MediaCommand::Toggle | MediaCommand::Play => start(self),
            MediaCommand::Pause => {
                if loaded && !paused {
                    self.toggle_pause();
                }
            }
            MediaCommand::Next => self.next(ctx),
            MediaCommand::Previous => self.previous(ctx),
            MediaCommand::Stop => self.stop_audio(),
            MediaCommand::SeekBy(secs) => {
                if let Ok(audio) = &self.audio
                    && audio.is_loaded()
                {
                    let length = audio.duration().map_or(f32::MAX, |d| d.as_secs_f32());
                    let target = (audio.position().as_secs_f32() + secs).clamp(0.0, length);
                    self.seek_at(target);
                }
            }
            MediaCommand::SeekTo(secs) => self.seek_at(secs),
        }
    }

    fn toggle_video(&mut self) {
        let visible = self.settings.layout.panel(PanelId::Video).visible;
        self.settings.layout.panel_mut(PanelId::Video).visible = !visible;
        if !visible {
            self.settings.layout.bring_to_front(PanelId::Video);
        }
        self.ctx.request_repaint();
    }

    /// Feeds the video player the current song and the audio clock.
    fn update_video(&mut self, ctx: &egui::Context) {
        let open = self.settings.layout.panel(PanelId::Video).visible;
        let loaded = matches!(&self.audio, Ok(a) if a.is_loaded());
        let id = self.current_track().filter(|t| t.is_youtube()).map(|t| t.id.clone()).filter(|_| open && loaded);
        let position = self.audio.as_ref().map(|a| a.position()).unwrap_or_default();
        let before = self.video.status().clone();
        self.video.update(&video::Wanted {
            id: id.as_deref(),
            cap: self.settings.video_quality,
            position,
            cache_dir: &self.cache_dir,
        });
        // A new status changes what the window shows, so draw it.
        if *self.video.status() != before {
            ctx.request_repaint();
        }
        let playing = matches!(&self.audio, Ok(a) if !a.is_paused());
        if id.is_some() && playing && matches!(self.video.status(), VideoStatus::Playing(_)) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.5);
        if self.volume > 0.0 {
            self.muted_volume = None;
        }
        if let Ok(audio) = &mut self.audio {
            audio.set_volume(self.volume);
        }
    }

    fn shortcuts_window(&mut self, ctx: &egui::Context) {
        // ⌘ on a Mac, Ctrl elsewhere: the key egui calls "command".
        let cmd = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
        let keys: [(String, &str); 11] = [
            ("Space".into(), "Play / pause"),
            ("← →".into(), "Seek 5 seconds"),
            (format!("{cmd} + ← →"), "Previous / next song"),
            ("↑ ↓".into(), "Volume"),
            ("M".into(), "Mute"),
            ("L".into(), "Like the current song"),
            ("V".into(), "Show / hide the video"),
            (format!("/  or  {cmd} + F"), "Search"),
            ("F1  or  ?".into(), "This help"),
            ("Drag a song".into(), "Drop it on Up next to queue it"),
            ("Drag a panel's handle".into(), "Move, float or dock it"),
        ];
        let mut open = self.shortcuts_open;
        egui::Window::new("Keyboard & mouse")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Grid::new("shortcuts").num_columns(2).spacing([28.0, 8.0]).show(ui, |ui| {
                    for (keys, what) in &keys {
                        ui.label(RichText::new(keys).strong().color(theme::accent()));
                        ui.label(*what);
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                let media = match self.media.as_ref().and_then(MediaKeys::error) {
                    Some(why) => format!("Media keys are unavailable here ({why})."),
                    None => "Play/pause, next, previous and stop keys work even when this window is in the background.".to_owned(),
                };
                ui.add(egui::Label::new(RichText::new(media).small().color(theme::text_dim())).wrap());
            });
        self.shortcuts_open = open;
    }

    /// Retargets the background glow when the playing song's cover color is known.
    fn update_ambient(&mut self, ctx: &egui::Context) {
        let color = self.current_track().and_then(|t| self.thumbs.color(&t.id));
        if let Some(color) = color
            && color != self.ambient_to
        {
            let now = ctx.input(|i| i.time);
            self.ambient_from = self.ambient_glow(ctx).0;
            self.ambient_to = color;
            self.ambient_started = now;
        }
    }

    /// The glow color (mid-blend) and how strongly to draw it, 0 to about 0.3.
    fn ambient_glow(&self, ctx: &egui::Context) -> (Color32, f32) {
        let now = ctx.input(|i| i.time);
        let t = ((now - self.ambient_started) / 0.8) as f32;
        if t < 1.0 && anim::motion_enabled() {
            ctx.request_repaint();
        }
        let blend = if anim::motion_enabled() { anim::ease_in_out_cubic(t) } else { 1.0 };
        let color = self.ambient_from.lerp_to_gamma(self.ambient_to, blend);
        let on = self.settings.ambient_glow && self.current_track().is_some();
        (color, 0.30 * anim::fade(ctx, "ambient-strength", on, 0.6))
    }

    /// Shows toasts and turns new library problems into toasts.
    fn show_notifications(&mut self, ctx: &egui::Context) {
        let message = self.library.message().map(str::to_owned);
        if message != self.last_library_message {
            if let Some(text) = &message {
                self.toasts.push(ctx, ToastKind::Error, text.clone());
            }
            self.last_library_message = message;
        }
        self.toasts.show(ctx);
    }

    /// What goes inside each panel, wherever the layout puts it.
    fn panel_content(&mut self, ui: &mut egui::Ui, id: PanelId) {
        match id {
            PanelId::Library => self.library_panel.ui(ui, &mut self.library, self.local_likes.len()),
            PanelId::Songs => self.results_panel(ui),
            PanelId::Queue => self.queue_panel(ui),
            PanelId::Player => self.player_bar(ui),
            PanelId::Video => self.video_panel(ui),
        }
    }

    // ---- drawing: top bar ----------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(vec2(34.0, 34.0)));
            ui.label(RichText::new("Sleepy Player").size(18.0).strong());
            ui.add_space(20.0);

            egui::ComboBox::from_id_salt("search_source")
                .selected_text(self.search_source.label())
                .width(112.0)
                .show_ui(ui, |ui| {
                    for source in [SearchSource::YouTube, SearchSource::SoundCloud, SearchSource::Library] {
                        ui.selectable_value(&mut self.search_source, source, source.label());
                    }
                });

            let hint = match self.search_source {
                SearchSource::YouTube => "Search YouTube, or paste a video or playlist link",
                SearchSource::SoundCloud => "Search SoundCloud, or paste a track or set link",
                SearchSource::Library => "Search your synced songs",
            };
            let width = (ui.available_width() - 352.0).max(120.0);
            let input = ui.add_sized(
                [width, 36.0],
                egui::TextEdit::singleline(&mut self.query)
                    .id(search_box_id())
                    .hint_text(hint)
                    .margin(Margin::symmetric(12, 9))
                    .font(egui::FontId::proportional(15.0)),
            );
            let submitted = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let focus = anim::fade(ui.ctx(), "search-focus", input.has_focus(), 0.18);
            if focus > 0.01 {
                ui.painter().rect_stroke(
                    input.rect.expand(1.0),
                    CornerRadius::same(theme::RADIUS),
                    Stroke::new(1.5, theme::accent().gamma_multiply(focus)),
                    egui::StrokeKind::Outside,
                );
            }

            let button = egui::Button::new(RichText::new("Search").strong().color(theme::on_accent()))
                .fill(theme::accent())
                .min_size(vec2(84.0, 36.0));
            let clicked = ui.add_enabled(!self.searching, button).clicked();
            if submitted || clicked {
                let ctx = ui.ctx().clone();
                self.submit_search(&ctx);
            }

            if ui.add(egui::Button::new("Theme").min_size(vec2(72.0, 36.0))).clicked() {
                self.theme_editor.toggle();
            }
            let video_open = self.settings.layout.panel(PanelId::Video).visible;
            let video_button = egui::Button::new("Video").min_size(vec2(72.0, 36.0)).selected(video_open);
            if ui.add(video_button).on_hover_text("Show the video, if the song has one (V)").clicked() {
                self.toggle_video();
            }
            let layout_button = ui.add(egui::Button::new("Layout").min_size(vec2(72.0, 36.0)));
            if layout_button.clicked() {
                self.open_layout_menu(layout_button.rect);
            }
        });
    }

    // ---- drawing: song list --------------------------------------------

    fn results_panel(&mut self, ui: &mut egui::Ui) {
        if self.results.is_empty() {
            self.empty_state(ui);
            return;
        }

        let ctx = ui.ctx().clone();
        let total: Duration = self.results.iter().filter_map(|t| t.duration).sum();
        let mut play_all = false;
        let mut shuffle = false;

        let header_alpha = entrance(ctx.input(|i| i.time), self.list_started, 0);
        ui.scope(|ui| {
            ui.set_opacity(header_alpha);
            self.results_header(ui, total, &mut play_all, &mut shuffle);
        });
        ui.add_space(12.0);
        self.results_list(ui, &ctx, play_all, shuffle);
    }

    fn results_header(&mut self, ui: &mut egui::Ui, total: Duration, play_all: &mut bool, shuffle: &mut bool) {
        ui.horizontal(|ui| {
            // Reserve room for the two buttons so a long title is cut, not overlapped.
            let title_width = (ui.available_width() - 232.0).max(80.0);
            ui.allocate_ui_with_layout(vec2(title_width, 54.0), Layout::top_down(Align::Min), |ui| {
                let title = if self.results_title.is_empty() { "Songs" } else { self.results_title.as_str() };
                ui.add(egui::Label::new(RichText::new(title).size(26.0).strong()).truncate());
                let mut subtitle = format!("{} songs", self.results.len());
                if !total.is_zero() {
                    subtitle = format!("{subtitle} · {}", format_total(total));
                }
                ui.label(RichText::new(subtitle).color(theme::text_dim()));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("Shuffle").strong()).min_size(vec2(96.0, 36.0))).clicked() {
                    *shuffle = true;
                }
                let button = egui::Button::new(RichText::new("▶  Play all").strong().color(theme::on_accent()))
                    .fill(theme::accent())
                    .min_size(vec2(116.0, 36.0));
                if ui.add(button).clicked() {
                    *play_all = true;
                }
            });
        });
    }

    fn results_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, play_all: bool, shuffle: bool) {
        let playing_id = self.current_track().map(|t| t.id.clone());
        let audio_moving = matches!(&self.audio, Ok(a) if a.is_loaded() && !a.is_paused());
        let now = ctx.input(|i| i.time);
        if self.list_epoch != self.list_epoch_seen {
            self.list_epoch_seen = self.list_epoch;
            self.list_started = now;
        }
        if now - self.list_started < ENTRANCE_TOTAL {
            ctx.request_repaint();
        }
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
            ui,
            ROW_HEIGHT,
            self.results.len(),
            |ui, range| {
                for index in range {
                    let track = &self.results[index];
                    let cover = self.thumbs.get_for(&track.id, track.thumbnail.as_deref());
                    let byline = byline(track);
                    let row = track_row(
                        ui,
                        &TrackRowData {
                            index,
                            key: &track.id,
                            title: &track.title,
                            artist: &byline,
                            duration: track.duration,
                            cover: cover.as_ref(),
                            playing: playing_id.as_deref() == Some(track.id.as_str()),
                            animated: audio_moving,
                            liked: self.is_liked(track),
                            like_tip: like_tip(track, self.is_liked(track)),
                            open_label: open_label(track.source),
                            enter: entrance(now, self.list_started, index),
                        },
                    );
                    if row.toggle_like {
                        action = Some(ListAction::Like(index, row.heart_center));
                    } else if row.open_in_music {
                        action = Some(ListAction::OpenInMusic(index));
                    } else if row.copy_link {
                        action = Some(ListAction::CopyLink(index));
                    } else if row.enqueue {
                        action = Some(ListAction::Enqueue(index));
                    } else if row.play {
                        action = Some(ListAction::Play(index));
                    }
                }
            },
        );

        match action {
            Some(ListAction::Play(i)) => self.play_list(ctx, self.results.clone(), i),
            Some(ListAction::Enqueue(i)) => {
                self.queue.push(self.results[i].clone());
                self.toasts.push(&self.ctx, ToastKind::Info, "Added to queue");
            }
            Some(ListAction::Like(i, origin)) => {
                let track = self.results[i].clone();
                self.toggle_like(&track, origin);
            }
            Some(ListAction::OpenInMusic(i)) => match open_url(&self.results[i]) {
                Some(url) => {
                    if let Err(e) = webbrowser::open(&url) {
                        self.status = format!("Could not open the browser: {e}");
                    }
                }
                None => self.status = "This song has no web page to open.".to_owned(),
            },
            Some(ListAction::CopyLink(i)) => {
                if let Some(url) = open_url(&self.results[i]) {
                    ctx.copy_text(url);
                    self.toasts.push(&self.ctx, ToastKind::Success, "Link copied");
                }
            }
            None => {}
        }
        if play_all {
            self.play_list(ctx, self.results.clone(), 0);
        }
        if shuffle {
            let mut tracks = self.results.clone();
            tracks.shuffle(&mut rand::rng());
            self.play_list(ctx, tracks, 0);
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        let (headline, hint) = if self.searching {
            ("Searching…", "")
        } else if self.results_from_library {
            ("Nothing here", "Try turning off \"Music only\" in the sidebar, or sync again.")
        } else {
            ("Find something to play", "Search above, or open a playlist from your library.")
        };

        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.32).max(40.0));
            let (rect, _) = ui.allocate_exact_size(vec2(72.0, 72.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 36.0, theme::surface());
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "♪",
                egui::FontId::proportional(34.0),
                theme::text_dim(),
            );
            ui.add_space(10.0);
            if self.searching {
                ui.spinner();
            }
            ui.label(RichText::new(headline).size(20.0).strong());
            if !hint.is_empty() {
                ui.label(RichText::new(hint).color(theme::text_dim()));
            }
        });
    }

    // ---- drawing: queue -------------------------------------------------

    fn queue_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let panel = ui.max_rect();
        let mut clear = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Up next").size(18.0).strong());
            if !self.queue.is_empty() {
                ui.label(RichText::new(self.queue.len().to_string()).color(theme::text_dim()));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.queue.is_empty() && ui.small_button("Clear").clicked() {
                    clear = true;
                }
            });
        });
        ui.add_space(6.0);

        if clear {
            self.stop_audio();
            self.queue.clear();
            self.current = None;
        }

        let dragging = egui::DragAndDrop::has_payload_of_type::<TrackDrag>(&ctx);
        let pointer = ctx.pointer_hover_pos().filter(|p| dragging && panel.contains(*p));
        let mut slot = None;

        if self.queue.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("Your queue is empty. Play a song, use + on any row, or drag songs here.").color(theme::text_dim()));
            slot = pointer.map(|_| 0);
        } else {
            let mut play = None;
            let mut remove = None;
            let mut line_y = None;
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
                ui,
                widgets::QUEUE_ROW_HEIGHT,
                self.queue.len(),
                |ui, range| {
                    for index in range {
                        let track = &self.queue[index];
                        let cover = self.thumbs.get_for(&track.id, track.thumbnail.as_deref());
                        let byline = byline(track);
                        let row = widgets::queue_row(
                            ui,
                            index,
                            &track.id,
                            &track.title,
                            &byline,
                            cover.as_ref(),
                            self.current == Some(index),
                        );
                        if row.remove {
                            remove = Some(index);
                        } else if row.play {
                            play = Some(index);
                        }
                        if let Some(p) = pointer {
                            if p.y < row.rect.center().y && slot.is_none() {
                                slot = Some(index);
                                line_y = Some(row.rect.top());
                            } else if index + 1 == self.queue.len() && slot.is_none() {
                                slot = Some(index + 1);
                                line_y = Some(row.rect.bottom());
                            }
                        }
                    }
                },
            );
            if let Some(y) = line_y {
                let fade = anim::fade(&ctx, "drop-line", true, 0.12);
                let x = panel.x_range();
                ui.painter().line_segment([egui::pos2(x.min, y), egui::pos2(x.max, y)], Stroke::new(2.5, theme::accent().gamma_multiply(fade)));
            }

            if let Some(index) = remove {
                self.remove_from_queue(index);
            } else if let Some(index) = play {
                self.play_index(&ctx, index);
            }
        }

        if dragging {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            let on = pointer.is_some();
            let glow = anim::fade(&ctx, "drop-glow", on, 0.15);
            if glow > 0.01 {
                ui.painter().rect_stroke(
                    panel.expand(4.0),
                    CornerRadius::same(theme::RADIUS),
                    Stroke::new(1.5, theme::accent().gamma_multiply(glow)),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(slot) = slot
                && ctx.input(|i| i.pointer.any_released())
                && let Some(drag) = egui::DragAndDrop::take_payload::<TrackDrag>(&ctx)
            {
                self.drop_into_queue(*drag, slot);
            }
        }
    }

    fn drop_into_queue(&mut self, drag: TrackDrag, slot: usize) {
        match drag.source {
            DragSource::Results => {
                if let Some(track) = self.results.get(drag.index).cloned() {
                    queue_ops::insert(&mut self.queue, &mut self.current, slot, track);
                    self.toasts.push(&self.ctx, ToastKind::Info, "Added to queue");
                }
            }
            DragSource::Queue => {
                if drag.index < self.queue.len() {
                    queue_ops::move_item(&mut self.queue, &mut self.current, drag.index, slot);
                }
            }
        }
    }

    /// The song being dragged, following the pointer.
    fn drag_ghost(&self, ctx: &egui::Context) {
        let Some(drag) = egui::DragAndDrop::payload::<TrackDrag>(ctx) else { return };
        let Some(pointer) = ctx.pointer_interact_pos() else { return };
        let track = match drag.source {
            DragSource::Results => self.results.get(drag.index),
            DragSource::Queue => self.queue.get(drag.index),
        };
        let Some(track) = track else { return };
        egui::Area::new(egui::Id::new("drag-ghost"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pointer + vec2(14.0, 10.0))
            .interactable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::surface_hover())
                    .stroke(Stroke::new(1.0, theme::accent()))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(Margin::symmetric(12, 8))
                    .shadow(egui::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(110) })
                    .show(ui, |ui| {
                        ui.set_max_width(260.0);
                        ui.add(egui::Label::new(RichText::new(&track.title).strong()).truncate());
                        ui.add(egui::Label::new(RichText::new(&track.channel).small().color(theme::text_dim())).truncate());
                    });
            });
    }

    // ---- drawing: video -------------------------------------------------

    fn video_panel(&mut self, ui: &mut egui::Ui) {
        let id = self.current_track().map(|t| t.id.clone());
        let heights = id.as_deref().map(|id| self.video.heights(id)).unwrap_or_default();
        let status = self.video.status().clone();

        ui.horizontal(|ui| {
            let (text, color) = match &status {
                VideoStatus::Idle => ("Play a song to see its video".to_owned(), theme::text_dim()),
                VideoStatus::Looking => ("Looking for the video…".to_owned(), theme::text_dim()),
                VideoStatus::NoVideo => ("This song has no video".to_owned(), theme::text_dim()),
                VideoStatus::Downloading(h) => (format!("Fetching {h}p…"), theme::text_dim()),
                VideoStatus::Playing(h) => (format!("{h}p"), theme::text_dim()),
                VideoStatus::Failed(_) => ("Video unavailable".to_owned(), theme::danger()),
            };
            ui.label(RichText::new(text).small().color(color));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if heights.is_empty() {
                    return;
                }
                let quality = self.settings.video_quality;
                let label = |cap: u32| if cap == 0 { "Auto".to_owned() } else { format!("{cap}p") };
                egui::ComboBox::from_id_salt("video-quality")
                    .selected_text(label(quality))
                    .width(84.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.settings.video_quality, 0, "Auto");
                        for h in &heights {
                            ui.selectable_value(&mut self.settings.video_quality, *h, format!("{h}p"));
                        }
                    });
                ui.label(RichText::new("Quality").small().color(theme::text_dim()));
            });
        });
        ui.add_space(6.0);

        let area = ui.available_rect_before_wrap();
        let texture = self.video.texture().map(egui::load::SizedTexture::from_handle);
        match texture {
            Some(texture) => {
                let size = texture.size;
                let scale = (area.width() / size.x).min(area.height() / size.y);
                let shown = egui::Rect::from_center_size(area.center(), size * scale);
                let image = egui::Image::from_texture(texture).fit_to_exact_size(shown.size()).corner_radius(8.0);
                let response = ui.put(shown, image.sense(egui::Sense::click()));
                ui.painter().rect_stroke(shown, 8.0, Stroke::new(1.0, theme::stroke()), egui::StrokeKind::Inside);
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.toggle_pause();
                }
            }
            None => {
                ui.painter().rect_filled(area, 8.0, theme::bg());
                let mut inner = ui.new_child(UiBuilder::new().max_rect(area.shrink(16.0)).layout(Layout::top_down(Align::Center)));
                inner.add_space((area.height() * 0.5 - 40.0).max(0.0));
                match &status {
                    VideoStatus::Looking | VideoStatus::Downloading(_) => {
                        inner.spinner();
                    }
                    VideoStatus::Failed(error) => {
                        inner.add(egui::Label::new(RichText::new(error).small().color(theme::danger())).wrap());
                        if inner.button("Try again").clicked() {
                            self.video.retry();
                        }
                    }
                    VideoStatus::NoVideo => {
                        inner.label(RichText::new("🎵").size(30.0).color(theme::text_dim()));
                    }
                    _ => {}
                }
            }
        }
    }

    // ---- drawing: player bar -------------------------------------------

    fn player_bar(&mut self, ui: &mut egui::Ui) {
        let area = ui.max_rect();
        if area.width() < COMPACT_PLAYER_WIDTH || area.height() > 150.0 {
            self.compact_player(ui, area);
            return;
        }
        let side = (area.width() * 0.28).clamp(220.0, 400.0);
        let left = egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + side, area.max.y));
        let right = egui::Rect::from_min_max(egui::pos2(area.max.x - side, area.min.y), area.max);
        let center = egui::Rect::from_min_max(
            egui::pos2(left.max.x + 16.0, area.min.y),
            egui::pos2(right.min.x - 16.0, area.max.y),
        );

        ui.scope_builder(UiBuilder::new().max_rect(left), |ui| self.now_playing(ui));
        ui.scope_builder(UiBuilder::new().max_rect(center), |ui| self.transport(ui));
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| self.volume_controls(ui));
    }

    /// The player stacked top to bottom, for narrow or tall placements.
    fn compact_player(&mut self, ui: &mut egui::Ui, area: egui::Rect) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let width = area.width();
            let rows = [
                (0, 64.0),
                (1, 56.0),
                (2, 24.0),
            ];
            for (which, height) in rows {
                let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
                ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| match which {
                    0 => self.now_playing(ui),
                    1 => self.transport(ui),
                    _ => self.volume_controls(ui),
                });
            }
        });
    }

    fn now_playing(&mut self, ui: &mut egui::Ui) {
        let current = self.current_track().cloned();
        let status = if !self.status.is_empty() {
            self.status.clone()
        } else {
            self.library.message().unwrap_or_default().to_owned()
        };
        let audio_error = self.audio.as_ref().err().cloned();

        let mut like = None;
        ui.horizontal_centered(|ui| {
            let (art, _) = ui.allocate_exact_size(vec2(60.0, 60.0), egui::Sense::hover());
            let texture = current.as_ref().and_then(|t| self.thumbs.get_for(&t.id, t.thumbnail.as_deref()));
            widgets::cover(ui, art, texture.as_ref(), 8);

            let heart_room = if current.is_some() { 44.0 } else { 0.0 };
            let text_width = (ui.available_width() - heart_room).max(60.0);
            ui.allocate_ui_with_layout(vec2(text_width, 64.0), Layout::top_down(Align::Min), |ui| {
                match &current {
                    Some(track) => {
                        ui.add(egui::Label::new(RichText::new(&track.title).size(15.0).strong()).truncate());
                        ui.add(egui::Label::new(RichText::new(byline(track)).color(theme::text_dim())).truncate());
                    }
                    None => {
                        ui.label(RichText::new("Nothing playing").size(15.0).strong());
                    }
                }
                if let Some(error) = audio_error.as_deref().filter(|_| status.is_empty()) {
                    ui.add(egui::Label::new(RichText::new(error).small().color(theme::danger())).truncate());
                } else if !status.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&status).small().color(theme::text_dim())).truncate());
                }
            });

            if let Some(track) = &current {
                let liked = self.is_liked(track);
                let tip = like_tip(track, liked);
                let heart = heart_button(ui, 38.0, liked).on_hover_text(tip);
                if heart.clicked() {
                    like = Some(heart.rect.center());
                }
            }
        });

        if let (Some(origin), Some(track)) = (like, current) {
            self.toggle_like(&track, origin);
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let loaded = matches!(&self.audio, Ok(a) if a.is_loaded());
        let (pos, dur, paused) = match &self.audio {
            Ok(a) => (a.position(), a.duration(), a.is_paused()),
            Err(_) => (Duration::ZERO, None, false),
        };
        let dur = dur.or_else(|| self.current_track().and_then(|t| t.duration));
        let playing = loaded && !paused;

        ui.vertical(|ui| {
            ui.add_space(2.0);
            // Centered row of buttons.
            let controls_width = 38.0 + 14.0 + 44.0 + 14.0 + 38.0;
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - controls_width) / 2.0).max(0.0));
                if icon_button(ui, Icon::Prev, 38.0, theme::text()).on_hover_text("Previous").clicked() {
                    self.previous(&ctx);
                }
                ui.add_space(6.0);
                if round_play_button(ui, playing, 44.0).clicked() {
                    if loaded {
                        self.toggle_pause();
                    } else if let Some(i) = self.current.or(if self.queue.is_empty() { None } else { Some(0) }) {
                        self.play_index(&ctx, i);
                    }
                }
                ui.add_space(6.0);
                if icon_button(ui, Icon::Next, 38.0, theme::text()).on_hover_text("Next").clicked() {
                    self.next(&ctx);
                }
            });

            // Progress: elapsed, slider, total.
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 18.0;
                let shown = pos.as_secs_f32();
                let total = dur.map(|d| d.as_secs_f32()).unwrap_or(0.0);
                let time_width = 46.0;

                ui.add_sized(
                    [time_width, 18.0],
                    egui::Label::new(
                        RichText::new(format_duration(Duration::from_secs_f32(self.seek_drag.unwrap_or(shown))))
                            .small()
                            .color(theme::text_dim()),
                    ),
                );
                ui.spacing_mut().slider_width = (ui.available_width() - time_width - ui.spacing().item_spacing.x).max(60.0);
                if total > 0.0 {
                    let mut value = self.seek_drag.unwrap_or(shown);
                    let resp = ui.add(egui::Slider::new(&mut value, 0.0..=total).show_value(false));
                    if resp.dragged() {
                        self.seek_drag = Some(value);
                    } else if let Some(target) = self.seek_drag.take() {
                        self.seek_at(target);
                    } else if resp.changed() {
                        self.seek_at(value);
                    }
                } else {
                    ui.add_enabled(false, egui::Slider::new(&mut 0.0_f32, 0.0..=1.0).show_value(false));
                }
                ui.add_sized(
                    [time_width, 18.0],
                    egui::Label::new(RichText::new(format_duration(dur.unwrap_or_default())).small().color(theme::text_dim())),
                );
            });
        });
    }

    fn volume_controls(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().slider_width = 120.0;
            ui.spacing_mut().interact_size.y = 20.0;
            let vol = ui.add(egui::Slider::new(&mut self.volume, 0.0..=1.5).show_value(false));
            if vol.changed() {
                self.set_volume(self.volume);
            }
            if vol.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta().y);
                if scroll != 0.0 {
                    self.set_volume(self.volume + scroll.signum() * 0.05);
                }
            }
            ui.label(RichText::new("🔊").color(theme::text_dim()));
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.media.is_none() {
            self.media = Some(MediaKeys::new(ctx.clone(), window_handle(frame)));
        }
        self.themes.tick(ctx);
        self.update_ambient(ctx);
        self.drain_messages(ctx);
        self.auto_advance(ctx);
        self.handle_keys(ctx);
        self.handle_media_keys(ctx);
        self.follow_likes_in_open_list();
        self.update_video(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top")
            .exact_size(TOP_BAR_HEIGHT)
            .frame(Frame::new().fill(theme::panel()).inner_margin(Margin::symmetric(16, 10)).stroke(Stroke::new(1.0, theme::stroke())))
            .show(ui, |ui| {
                self.top_bar(ui);
            });

        self.dock_host(ui);

        self.theme_editor.show(ui.ctx(), &mut self.themes, &mut self.settings);
        self.shortcuts_window(ui.ctx());
        self.drag_ghost(ui.ctx());
        self.show_notifications(ui.ctx());
        fx::paint(ui.ctx());
        self.settings_store.update(&self.settings);

        // Keep the progress bar moving while audio plays.
        if matches!(&self.audio, Ok(a) if a.is_loaded() && !a.is_paused()) {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }
}

/// The native window handle, which Windows needs for its media controls.
#[cfg(windows)]
fn window_handle(frame: &eframe::Frame) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(windows))]
fn window_handle(_frame: &eframe::Frame) -> Option<*mut std::ffi::c_void> {
    None
}

/// The logo as a texture, shrunk to twice its on-screen size so it stays crisp.
fn load_logo(ctx: &egui::Context) -> egui::TextureHandle {
    let image = image::load_from_memory(crate::ICON_PNG)
        .map(|img| img.resize(72, 72, image::imageops::FilterType::Lanczos3).into_rgba8())
        .unwrap_or_else(|_| image::RgbaImage::new(1, 1));
    let size = [image.width() as usize, image.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    ctx.load_texture("logo", pixels, egui::TextureOptions::LINEAR)
}

fn search_box_id() -> egui::Id {
    egui::Id::new("search-box")
}

/// Time between one row starting to appear and the next, in seconds.
const ENTRANCE_STAGGER: f64 = 0.022;
const ENTRANCE_DURATION: f64 = 0.30;
/// Rows that fit on screen: after this long every entrance has finished.
const ENTRANCE_TOTAL: f64 = ENTRANCE_DURATION + 16.0 * ENTRANCE_STAGGER;

/// 0 to 1 progress of row `index` sliding in after the list changed at `started`.
fn entrance(now: f64, started: f64, index: usize) -> f32 {
    if !anim::motion_enabled() {
        return 1.0;
    }
    let t = (now - started - index as f64 * ENTRANCE_STAGGER) / ENTRANCE_DURATION;
    anim::ease_out_cubic(t as f32)
}

/// Opens the on-disk library cache, or an in-memory one (with a note for the
/// status line) if the file cannot be used.
fn open_library_cache() -> (CacheHandle, Option<String>) {
    match Cache::open(Cache::default_path()) {
        Ok(cache) => (CacheHandle::new(cache), None),
        Err(e) => {
            let memory = Cache::open_in_memory().expect("in-memory SQLite is always available");
            (CacheHandle::new(memory), Some(format!("Library cache unavailable ({e}); changes will not be saved.")))
        }
    }
}

/// Library tracks play through the same yt-dlp path as search results.
fn into_playable(track: models::Track) -> Track {
    Track::youtube(track.video_id, track.title, track.artist, track.duration)
}

/// Where a song can be opened in YouTube Music (to like it there, for example).
/// The artist line of a row; songs from other sites say where they are from.
fn byline(track: &Track) -> String {
    match track.source {
        Source::YouTube => track.channel.clone(),
        other if track.channel.is_empty() => other.label().to_owned(),
        other => format!("{} · {}", track.channel, other.label()),
    }
}

/// The "Liked songs" list: likes from YouTube and from the app itself (SoundCloud)
/// mixed in the order they were made, newest first. `youtube_time` gives a
/// YouTube like's time; likes of unknown age (0) keep their own order below
/// everything dated.
fn liked_list(local: &[Track], youtube: Vec<Track>, youtube_time: impl Fn(&str) -> u64) -> Vec<Track> {
    let mut all: Vec<(u64, Track)> = youtube
        .into_iter()
        .map(|t| (youtube_time(&t.id), t))
        .chain(local.iter().map(|t| (t.liked_at.unwrap_or(0), t.clone())))
        .collect();
    // Stable, so likes with equal times stay in the order they came in.
    all.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    all.into_iter().map(|(_, t)| t).collect()
}

/// Makes `list` (the open "Liked songs") match the hearts of `touched`: a liked
/// song missing from it is added on top, an unliked one still in it is removed.
fn follow_likes(list: &mut Vec<Track>, touched: &[Track], liked: &std::collections::HashSet<String>) {
    for track in touched {
        let present = list.iter().any(|t| t.id == track.id);
        match (liked.contains(&track.id), present) {
            (true, false) => list.insert(0, track.clone()),
            (false, true) => list.retain(|t| t.id != track.id),
            _ => {}
        }
    }
}

/// Hover text for a song's heart.
fn like_tip(track: &Track, liked: bool) -> &'static str {
    match (track.source, liked) {
        (Source::YouTube, liked) => widgets::like_tooltip(liked),
        (Source::SoundCloud, true) => "Remove from Liked songs",
        (Source::SoundCloud, false) => "Add to Liked songs",
    }
}

fn open_label(source: Source) -> &'static str {
    match source {
        Source::YouTube => "Open in YouTube Music",
        Source::SoundCloud => "Open on SoundCloud",
    }
}

/// The song's own page, where it has one.
fn open_url(track: &Track) -> Option<String> {
    match track.source {
        Source::YouTube => Some(music_url(&track.id)),
        _ => track.page_url.clone(),
    }
}

fn music_url(video_id: &str) -> String {
    format!("https://music.youtube.com/watch?v={video_id}")
}

/// The reverse, for tracks the user likes from the player.
fn into_model(track: &Track) -> models::Track {
    models::Track {
        video_id: track.id.clone(),
        title: track.title.clone(),
        artist: track.channel.clone(),
        duration: track.duration,
        thumbnail_url: None,
        category_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_links_point_at_the_song() {
        assert_eq!(music_url("abc123"), "https://music.youtube.com/watch?v=abc123");
    }

    #[test]
    fn rows_say_where_a_song_is_from_and_where_to_open_it() {
        let youtube = Track::youtube("abc".into(), "T".into(), "Chan".into(), None);
        assert_eq!(byline(&youtube), "Chan", "YouTube songs need no label");
        assert_eq!(open_url(&youtube).as_deref(), Some("https://music.youtube.com/watch?v=abc"));
        assert_eq!(open_label(Source::YouTube), "Open in YouTube Music");

        let soundcloud = Track {
            source: Source::SoundCloud,
            page_url: Some("https://soundcloud.com/a/b".into()),
            ..Track::youtube("sc-1".into(), "T".into(), "Fox".into(), None)
        };
        assert_eq!(byline(&soundcloud), "Fox · SoundCloud");
        assert_eq!(open_url(&soundcloud).as_deref(), Some("https://soundcloud.com/a/b"));

        let nameless = Track { channel: String::new(), ..soundcloud.clone() };
        assert_eq!(byline(&nameless), "SoundCloud");
        let no_page = Track { page_url: None, ..soundcloud };
        assert_eq!(open_url(&no_page), None);
        assert!(!no_page.is_youtube());
    }

    #[test]
    fn youtube_and_soundcloud_likes_are_mixed_by_when_they_were_liked() {
        let sc = |n: u32, at: u64| Track { liked_at: Some(at), source: Source::SoundCloud, ..Track::youtube(format!("sc-{n}"), format!("S{n}"), String::new(), None) };
        let yt = |id: &str| Track::youtube(id.into(), id.into(), String::new(), None);
        let times = |id: &str| match id {
            "y-new" => 500,
            "y-mid" => 300,
            _ => 0, // liked before the app counted
        };
        // The app keeps its own likes newest first; YouTube's list is newest first too.
        let list = liked_list(&[sc(2, 400), sc(1, 100)], vec![yt("y-new"), yt("y-mid"), yt("old1"), yt("old2")], times);
        let ids: Vec<_> = list.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["y-new", "sc-2", "y-mid", "sc-1", "old1", "old2"], "interleaved, undated ones last in their own order");

        let only_old = liked_list(&[], vec![yt("a"), yt("b")], |_| 0);
        assert_eq!(only_old.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn the_open_liked_list_follows_hearts_and_undoes_refused_likes() {
        use std::collections::HashSet;
        let yt = |id: &str| Track::youtube(id.into(), id.into(), String::new(), None);
        let ids = |list: &[Track]| list.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let mut list = vec![yt("a"), yt("b")];

        // Liking "new" puts it on top.
        let liked: HashSet<String> = ["new".to_owned()].into();
        follow_likes(&mut list, &[yt("new")], &liked);
        assert_eq!(ids(&list), ["new", "a", "b"]);
        follow_likes(&mut list, &[yt("new")], &liked);
        assert_eq!(ids(&list), ["new", "a", "b"], "not added twice");

        // YouTube refuses the like, so the heart goes back: it leaves the list.
        follow_likes(&mut list, &[yt("new")], &HashSet::new());
        assert_eq!(ids(&list), ["a", "b"]);

        // Unliking a song that was already there removes it; others stay.
        follow_likes(&mut list, &[yt("a")], &HashSet::new());
        assert_eq!(ids(&list), ["b"]);
    }

    #[test]
    fn track_conversions_keep_the_playable_fields() {
        let playable = Track::youtube("abc".into(), "Song".into(), "Artist".into(), Some(Duration::from_secs(200)));
        let model = into_model(&playable);
        assert_eq!((model.video_id.as_str(), model.artist.as_str()), ("abc", "Artist"));
        assert_eq!(into_playable(model), playable);
    }
}
