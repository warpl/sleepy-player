//! UI state and the playback state machine. Blocking work (yt-dlp) runs on
//! short-lived threads that report back over a channel; the UI thread only
//! ever touches the audio device and state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use eframe::egui::{self, Key, RichText};
use ytmusic_core::cache::{Cache, CacheHandle};
use ytmusic_core::config::GoogleConfig;
use ytmusic_core::library::{Auth, Library, LibraryEvent};
use ytmusic_core::models;

use crate::audio::Audio;
use crate::library_ui::LibraryPanel;
use crate::ytdlp::{self, Track};

const SEARCH_LIMIT: usize = 30;
/// Within this many seconds of the start, "previous" goes to the last track
/// instead of restarting the current one, matching most players.
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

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
            _runtime: runtime,
        }
    }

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

    fn show_library_tracks(&mut self, title: String, tracks: Vec<models::Track>) {
        self.searching = false;
        self.status = if tracks.is_empty() { "Nothing here.".to_owned() } else { String::new() };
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

    fn search_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("search_source")
                .selected_text(self.search_source.label())
                .width(90.0)
                .show_ui(ui, |ui| {
                    for source in [SearchSource::YouTube, SearchSource::Library] {
                        ui.selectable_value(&mut self.search_source, source, source.label());
                    }
                });
            let hint = match self.search_source {
                SearchSource::YouTube => "Search YouTube, or paste a video/playlist URL",
                SearchSource::Library => "Search your synced playlists and likes",
            };
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(hint)
                    .desired_width(ui.available_width() - 90.0),
            );
            let submit = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let clicked = ui
                .add_enabled(!self.searching, egui::Button::new("Search"))
                .clicked();
            if submit || clicked {
                match self.search_source {
                    SearchSource::YouTube => {
                        let ctx = ui.ctx().clone();
                        self.start_search(&ctx);
                    }
                    SearchSource::Library => self.library.search(&self.query),
                }
            }
        });
    }

    fn now_playing(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let title = self
            .current_track()
            .map(|t| (t.title.clone(), t.channel.clone()))
            .unwrap_or_else(|| ("Nothing playing".to_owned(), String::new()));

        ui.add_space(4.0);
        ui.label(RichText::new(title.0).strong().size(15.0));
        ui.label(RichText::new(title.1).weak());

        let loaded = matches!(&self.audio, Ok(a) if a.is_loaded());
        let (pos, dur, paused) = match &self.audio {
            Ok(a) => (a.position(), a.duration(), a.is_paused()),
            Err(_) => (Duration::ZERO, None, false),
        };
        let dur = dur.or_else(|| self.current_track().and_then(|t| t.duration));

        ui.horizontal(|ui| {
            if ui.button("⏮").clicked() {
                self.previous(&ctx);
            }
            let label = if loaded && !paused { "⏸" } else { "▶" };
            if ui.button(label).clicked() {
                if loaded {
                    self.toggle_pause();
                } else if let Some(i) = self.current.or(if self.queue.is_empty() { None } else { Some(0) }) {
                    self.play_index(&ctx, i);
                }
            }
            if ui.button("⏭").clicked() {
                self.next(&ctx);
            }

            let shown = pos.as_secs_f32();
            let total = dur.map(|d| d.as_secs_f32()).unwrap_or(0.0);
            ui.label(fmt_time(Duration::from_secs_f32(self.seek_drag.unwrap_or(shown))));

            let bar_width = (ui.available_width() - 200.0).max(80.0);
            ui.spacing_mut().slider_width = bar_width;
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

            ui.label(fmt_time(dur.unwrap_or_default()));
            ui.label("🔊");
            let vol = ui.add(egui::Slider::new(&mut self.volume, 0.0..=1.5).show_value(false));
            if vol.changed() && let Ok(audio) = &mut self.audio {
                audio.set_volume(self.volume);
            }
        });

        if let Err(e) = &self.audio {
            ui.colored_label(egui::Color32::LIGHT_RED, e);
        }
        if !self.status.is_empty() {
            ui.label(RichText::new(&self.status).weak());
        }
        ui.add_space(4.0);
    }

    fn seek_at(&mut self, secs: f32) {
        if let Ok(audio) = &mut self.audio {
            audio.seek(Duration::from_secs_f32(secs.max(0.0)));
        }
    }

    fn queue_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.heading("Queue");
            if ui.small_button("Clear").clicked() {
                self.stop_audio();
                self.queue.clear();
                self.current = None;
            }
        });
        ui.separator();

        let mut clicked = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, track) in self.queue.iter().enumerate() {
                let selected = self.current == Some(i);
                if ui.selectable_label(selected, &track.title).clicked() {
                    clicked = Some(i);
                }
            }
        });
        if let Some(i) = clicked {
            self.play_index(&ctx, i);
        }
    }

    fn results_panel(&mut self, ui: &mut egui::Ui) {
        if self.results.is_empty() {
            let text = if self.searching {
                "Searching…".to_owned()
            } else if self.results_from_library {
                format!("{}: nothing here.", self.results_title)
            } else {
                "Search for something to play.".to_owned()
            };
            ui.centered_and_justified(|ui| {
                ui.label(text);
            });
            return;
        }

        if !self.results_title.is_empty() {
            ui.heading(&self.results_title);
            ui.separator();
        }

        let mut play_from = None;
        let mut enqueue = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, track) in self.results.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button("▶").on_hover_text("Play now (queue this list)").clicked() {
                        play_from = Some(i);
                    }
                    if ui.button("+").on_hover_text("Add to queue").clicked() {
                        enqueue = Some(i);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&track.title).strong());
                        let meta = match track.duration {
                            Some(d) => format!("{}  ·  {}", track.channel, fmt_time(d)),
                            None => track.channel.clone(),
                        };
                        ui.label(RichText::new(meta).weak());
                    });
                });
                ui.add_space(2.0);
            }
        });

        let ctx = ui.ctx().clone();
        if let Some(i) = enqueue {
            self.queue.push(self.results[i].clone());
        }
        if let Some(i) = play_from {
            self.queue = self.results.clone();
            self.play_index(&ctx, i);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_messages(ctx);
        self.auto_advance(ctx);
        self.handle_keys(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("search").show(ui, |ui| {
            ui.add_space(6.0);
            self.search_bar(ui);
            ui.add_space(6.0);
        });

        egui::Panel::bottom("now_playing").show(ui, |ui| {
            self.now_playing(ui);
        });

        egui::Panel::left("library").default_size(230.0).show(ui, |ui| {
            self.library_panel.ui(ui, &mut self.library);
        });

        egui::Panel::left("queue").default_size(260.0).show(ui, |ui| {
            self.queue_panel(ui);
        });

        egui::CentralPanel::default().show(ui, |ui| {
            self.results_panel(ui);
        });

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

fn fmt_time(d: Duration) -> String {
    let total = d.as_secs();
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_time() {
        assert_eq!(fmt_time(Duration::from_secs(5)), "0:05");
        assert_eq!(fmt_time(Duration::from_secs(215)), "3:35");
        assert_eq!(fmt_time(Duration::from_secs(3723)), "1:02:03");
    }
}
