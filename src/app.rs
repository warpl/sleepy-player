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

use eframe::egui::{self, Align, Frame, Key, Layout, Margin, RichText, Stroke, UiBuilder, vec2};
use rand::seq::SliceRandom;
use ytmusic_core::cache::{Cache, CacheHandle};
use ytmusic_core::config::GoogleConfig;
use ytmusic_core::library::{Auth, Library, LibraryEvent};
use ytmusic_core::models;

use crate::anim;
use crate::audio::Audio;
use crate::library_ui::LibraryPanel;
use crate::theme;
use crate::settings::{Settings, SettingsStore};
use crate::theme::{ThemeController, ThemeLibrary};
use crate::theme_ui::ThemeEditor;
use crate::thumbs::Thumbnails;
use crate::widgets::{
    self, Icon, ROW_HEIGHT, TrackRowData, format_duration, format_total, icon_button, round_play_button, track_row,
};
use crate::ytdlp::{self, Track};

const SEARCH_LIMIT: usize = 30;
/// Within this many seconds of the start, "previous" goes to the last track
/// instead of restarting the current one, matching most players.
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

const TOP_BAR_HEIGHT: f32 = 60.0;
const PLAYER_HEIGHT: f32 = 96.0;
const LIBRARY_WIDTH: f32 = 252.0;
const QUEUE_WIDTH: f32 = 312.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SearchSource {
    #[default]
    YouTube,
    Library,
}

impl SearchSource {
    fn label(self) -> &'static str {
        match self {
            Self::YouTube => "YouTube",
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
    Like(usize),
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
    thumbs: Thumbnails,
    settings: Settings,
    settings_store: SettingsStore,
    themes: ThemeController,
    theme_editor: ThemeEditor,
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
            thumbs,
            settings,
            settings_store,
            themes,
            theme_editor: ThemeEditor::default(),
            _runtime: runtime,
        }
    }

    // ---- searching ------------------------------------------------------

    fn start_search(&mut self, ctx: &egui::Context) {
        let query = self.query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.searching = true;
        self.pending_title = format!("YouTube: \"{query}\"");
        self.status = format!("Searching for \"{query}\"…");

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = ytdlp::search(&query, SEARCH_LIMIT);
            let _ = tx.send(Msg::SearchDone(result));
            ctx.request_repaint();
        });
    }

    fn submit_search(&mut self, ctx: &egui::Context) {
        match self.search_source {
            SearchSource::YouTube => self.start_search(ctx),
            SearchSource::Library => self.library.search(&self.query),
        }
    }

    // ---- playback -------------------------------------------------------

    /// Starts downloading `id` unless it is already pending or cached.
    fn ensure_download(&mut self, ctx: &egui::Context, id: &str) {
        if matches!(self.downloads.get(id), Some(Download::Pending | Download::Ready(_))) {
            return;
        }
        self.downloads.insert(id.to_owned(), Download::Pending);

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let cache_dir = self.cache_dir.clone();
        let id = id.to_owned();
        std::thread::spawn(move || {
            let result = ytdlp::fetch_audio(&id, &cache_dir);
            let _ = tx.send(Msg::DownloadDone { id, result });
            ctx.request_repaint();
        });
    }

    fn play_index(&mut self, ctx: &egui::Context, index: usize) {
        let Some(track) = self.queue.get(index).cloned() else {
            return;
        };
        self.current = Some(index);
        self.status.clear();

        // Start fetching the next track while this one plays, so the
        // transition is immediate.
        if let Some(next) = self.queue.get(index + 1).map(|t| t.id.clone()) {
            self.ensure_download(ctx, &next);
        }

        match self.downloads.get(&track.id).cloned() {
            Some(Download::Ready(path)) => self.load(&path),
            Some(Download::Pending) => {
                self.stop_audio();
            }
            Some(Download::Failed) | None => {
                self.stop_audio();
                self.ensure_download(ctx, &track.id);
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

    fn toggle_like(&mut self, track: &Track) {
        let liked = self.library.is_liked(&track.id);
        self.library.set_liked(into_model(track), !liked);
    }

    // ---- background messages -------------------------------------------

    fn show_library_tracks(&mut self, title: String, tracks: Vec<models::Track>) {
        self.searching = false;
        self.status.clear();
        self.results = tracks.into_iter().map(into_playable).collect();
        self.results_title = title;
        self.results_from_library = true;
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
                        }
                        Err(e) => self.status = format!("Search failed: {e}"),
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
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Space)) {
            self.toggle_pause();
        }
    }

    // ---- drawing: top bar ----------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("♪").size(24.0).strong().color(theme::accent()));
            ui.label(RichText::new("YT Music").size(18.0).strong());
            ui.add_space(20.0);

            egui::ComboBox::from_id_salt("search_source")
                .selected_text(self.search_source.label())
                .width(104.0)
                .show_ui(ui, |ui| {
                    for source in [SearchSource::YouTube, SearchSource::Library] {
                        ui.selectable_value(&mut self.search_source, source, source.label());
                    }
                });

            let hint = match self.search_source {
                SearchSource::YouTube => "Search YouTube, or paste a video or playlist link",
                SearchSource::Library => "Search your synced songs",
            };
            let width = (ui.available_width() - 196.0).max(120.0);
            let input = ui.add_sized(
                [width, 36.0],
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(hint)
                    .margin(Margin::symmetric(12, 9))
                    .font(egui::FontId::proportional(15.0)),
            );
            let submitted = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));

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
                    shuffle = true;
                }
                let button = egui::Button::new(RichText::new("▶  Play all").strong().color(theme::on_accent()))
                    .fill(theme::accent())
                    .min_size(vec2(116.0, 36.0));
                if ui.add(button).clicked() {
                    play_all = true;
                }
            });
        });
        ui.add_space(12.0);

        let playing_id = self.current_track().map(|t| t.id.clone());
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
            ui,
            ROW_HEIGHT,
            self.results.len(),
            |ui, range| {
                for index in range {
                    let track = &self.results[index];
                    let cover = self.thumbs.get(&track.id);
                    let row = track_row(
                        ui,
                        &TrackRowData {
                            index,
                            title: &track.title,
                            artist: &track.channel,
                            duration: track.duration,
                            cover: cover.as_ref(),
                            playing: playing_id.as_deref() == Some(track.id.as_str()),
                            liked: self.library.is_liked(&track.id),
                        },
                    );
                    if row.toggle_like {
                        action = Some(ListAction::Like(index));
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
            Some(ListAction::Play(i)) => self.play_list(&ctx, self.results.clone(), i),
            Some(ListAction::Enqueue(i)) => self.queue.push(self.results[i].clone()),
            Some(ListAction::Like(i)) => {
                let track = self.results[i].clone();
                self.toggle_like(&track);
            }
            Some(ListAction::OpenInMusic(i)) => {
                let url = music_url(&self.results[i].id);
                if let Err(e) = webbrowser::open(&url) {
                    self.status = format!("Could not open the browser: {e}");
                }
            }
            Some(ListAction::CopyLink(i)) => {
                let url = music_url(&self.results[i].id);
                ctx.copy_text(url);
                self.status = "Link copied.".to_owned();
            }
            None => {}
        }
        if play_all {
            self.play_list(&ctx, self.results.clone(), 0);
        }
        if shuffle {
            let mut tracks = self.results.clone();
            tracks.shuffle(&mut rand::rng());
            self.play_list(&ctx, tracks, 0);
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
        if self.queue.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("Your queue is empty. Play a song, or use + on any row to add it.").color(theme::text_dim()));
            return;
        }

        let mut play = None;
        let mut remove = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
            ui,
            widgets::QUEUE_ROW_HEIGHT,
            self.queue.len(),
            |ui, range| {
                for index in range {
                    let track = &self.queue[index];
                    let cover = self.thumbs.get(&track.id);
                    let row = widgets::queue_row(
                        ui,
                        index,
                        &track.title,
                        &track.channel,
                        cover.as_ref(),
                        self.current == Some(index),
                    );
                    if row.remove {
                        remove = Some(index);
                    } else if row.play {
                        play = Some(index);
                    }
                }
            },
        );

        if let Some(index) = remove {
            self.remove_from_queue(index);
        } else if let Some(index) = play {
            self.play_index(&ctx, index);
        }
    }

    // ---- drawing: player bar -------------------------------------------

    fn player_bar(&mut self, ui: &mut egui::Ui) {
        let area = ui.max_rect();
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

    fn now_playing(&mut self, ui: &mut egui::Ui) {
        let current = self.current_track().cloned();
        let status = if !self.status.is_empty() {
            self.status.clone()
        } else {
            self.library.message().unwrap_or_default().to_owned()
        };
        let audio_error = self.audio.as_ref().err().cloned();

        let mut like = false;
        ui.horizontal_centered(|ui| {
            let (art, _) = ui.allocate_exact_size(vec2(60.0, 60.0), egui::Sense::hover());
            let texture = current.as_ref().and_then(|t| self.thumbs.get(&t.id));
            widgets::cover(ui, art, texture.as_ref(), 8);

            let heart_room = if current.is_some() { 44.0 } else { 0.0 };
            let text_width = (ui.available_width() - heart_room).max(60.0);
            ui.allocate_ui_with_layout(vec2(text_width, 64.0), Layout::top_down(Align::Min), |ui| {
                match &current {
                    Some(track) => {
                        ui.add(egui::Label::new(RichText::new(&track.title).size(15.0).strong()).truncate());
                        ui.add(egui::Label::new(RichText::new(&track.channel).color(theme::text_dim())).truncate());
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
                let liked = self.library.is_liked(&track.id);
                let color = if liked { theme::accent() } else { theme::text_dim() };
                let tip = widgets::like_tooltip(liked);
                if icon_button(ui, Icon::Heart { filled: liked }, 38.0, color).on_hover_text(tip).clicked() {
                    like = true;
                }
            }
        });

        if like && let Some(track) = current {
            self.toggle_like(&track);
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
            if vol.changed() && let Ok(audio) = &mut self.audio {
                audio.set_volume(self.volume);
            }
            ui.label(RichText::new("🔊").color(theme::text_dim()));
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.themes.tick(ctx);
        self.drain_messages(ctx);
        self.auto_advance(ctx);
        self.handle_keys(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let bar = || Frame::new().fill(theme::panel()).inner_margin(Margin::symmetric(16, 10));
        let side = || Frame::new().fill(theme::panel()).inner_margin(Margin::same(14));

        egui::Panel::top("top").exact_size(TOP_BAR_HEIGHT).frame(bar().stroke(Stroke::new(1.0, theme::stroke()))).show(ui, |ui| {
            self.top_bar(ui);
        });

        egui::Panel::bottom("player")
            .exact_size(PLAYER_HEIGHT)
            .frame(bar().stroke(Stroke::new(1.0, theme::stroke())))
            .show(ui, |ui| {
                self.player_bar(ui);
            });

        egui::Panel::left("library")
            .exact_size(LIBRARY_WIDTH)
            .resizable(false)
            .frame(side().stroke(Stroke::new(1.0, theme::stroke())))
            .show(ui, |ui| {
                self.library_panel.ui(ui, &mut self.library);
            });

        egui::Panel::right("queue")
            .exact_size(QUEUE_WIDTH)
            .resizable(false)
            .frame(side().stroke(Stroke::new(1.0, theme::stroke())))
            .show(ui, |ui| {
                self.queue_panel(ui);
            });

        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::bg()).inner_margin(Margin::symmetric(24, 18)))
            .show(ui, |ui| {
                self.results_panel(ui);
            });

        self.theme_editor.show(ui.ctx(), &mut self.themes, &mut self.settings);
        self.settings_store.update(&self.settings);

        // Keep the progress bar moving while audio plays.
        if matches!(&self.audio, Ok(a) if a.is_loaded() && !a.is_paused()) {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }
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
    Track { id: track.video_id, title: track.title, channel: track.artist, duration: track.duration }
}

/// Where a song can be opened in YouTube Music (to like it there, for example).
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
    fn track_conversions_keep_the_playable_fields() {
        let playable = Track {
            id: "abc".into(),
            title: "Song".into(),
            channel: "Artist".into(),
            duration: Some(Duration::from_secs(200)),
        };
        let model = into_model(&playable);
        assert_eq!((model.video_id.as_str(), model.artist.as_str()), ("abc", "Artist"));
        assert_eq!(into_playable(model), playable);
    }
}
