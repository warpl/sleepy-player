//! The Spotify part of the sidebar and the state behind it: client setup,
//! sign-in, the user's playlists and liked songs, and catalog search.
//!
//! Work runs on the background runtime; results come back over a channel and
//! are handed to the app as [`SpotifyEvent`]s.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, Margin, RichText};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use ytmusic_core::auth::AuthError;
use ytmusic_core::spotify::{SpotifyClient, SpotifyConfig, SpotifyError, SpotifyPlaylist, SpotifyTrack};

use crate::theme;
use crate::widgets::nav_item;
use crate::ytdlp::Track;

/// What the user picked in the sidebar.
pub enum SpotifyAction {
    OpenLiked,
    OpenPlaylist { id: String, name: String },
}

/// Something the app has to show.
pub enum SpotifyEvent {
    /// Songs to put in the song list under `title`.
    Songs { title: String, tracks: Vec<Track> },
    /// Something went wrong; shown as a notification.
    Problem(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Auth {
    NeedsClientId,
    Checking,
    SignedOut,
    SigningIn,
    SignedIn,
}

enum Message {
    Checked(bool),
    SignedIn(Result<(), AuthError>),
    Profile(Result<(String, Vec<SpotifyPlaylist>), SpotifyError>),
    Songs { title: String, result: Result<Vec<SpotifyTrack>, SpotifyError> },
}

pub struct SpotifyHub {
    rt: Handle,
    ctx: egui::Context,
    tx: Sender<Message>,
    rx: Receiver<Message>,
    client: Option<Arc<SpotifyClient>>,
    auth: Auth,
    name: String,
    playlists: Vec<SpotifyPlaylist>,
    /// Requests in flight, for the spinner.
    busy: usize,
    cancel: Option<CancellationToken>,
    client_id_input: String,
    input_error: Option<String>,
    /// The entry whose songs are showing: "liked" or a playlist id.
    selected: Option<String>,
    events: Vec<SpotifyEvent>,
}

impl SpotifyHub {
    pub fn new(rt: Handle, ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut hub = Self {
            rt,
            ctx,
            tx,
            rx,
            client: None,
            auth: Auth::NeedsClientId,
            name: String::new(),
            playlists: Vec::new(),
            busy: 0,
            cancel: None,
            client_id_input: String::new(),
            input_error: None,
            selected: None,
            events: Vec::new(),
        };
        if let Some(config) = SpotifyConfig::load() {
            hub.configure(&config);
        }
        hub
    }

    pub fn is_signed_in(&self) -> bool {
        self.auth == Auth::SignedIn
    }

    fn configure(&mut self, config: &SpotifyConfig) {
        let client = Arc::new(SpotifyClient::with_client_id(config));
        self.client = Some(Arc::clone(&client));
        self.auth = Auth::Checking;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let signed_in = client.tokens().is_signed_in().await;
            let _ = tx.send(Message::Checked(signed_in));
            ctx.request_repaint();
        });
    }

    /// Runs `job` on the background runtime and delivers its message.
    fn spawn<F>(&mut self, job: F)
    where
        F: std::future::Future<Output = Message> + Send + 'static,
    {
        self.busy += 1;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let _ = tx.send(job.await);
            ctx.request_repaint();
        });
    }

    fn load_profile(&mut self) {
        let Some(client) = self.client.clone() else { return };
        self.spawn(async move {
            let result = async { Ok((client.display_name().await?, client.playlists().await?)) }.await;
            Message::Profile(result)
        });
    }

    fn sign_in(&mut self) {
        let Some(client) = self.client.clone() else { return };
        let cancel = CancellationToken::new();
        self.cancel = Some(cancel.clone());
        self.auth = Auth::SigningIn;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let result = client
                .tokens()
                .sign_in(&cancel, |url| {
                    let _ = webbrowser::open(url.as_str());
                })
                .await;
            let _ = tx.send(Message::SignedIn(result));
            ctx.request_repaint();
        });
    }

    fn sign_out(&mut self) {
        if let Some(client) = self.client.clone() {
            self.rt.spawn(async move {
                let _ = client.tokens().sign_out().await;
            });
        }
        self.auth = Auth::SignedOut;
        self.playlists.clear();
        self.name.clear();
        self.selected = None;
    }

    /// Loads the songs behind a sidebar choice.
    pub fn open(&mut self, action: SpotifyAction) {
        let Some(client) = self.client.clone() else { return };
        match action {
            SpotifyAction::OpenLiked => {
                self.selected = Some("liked".to_owned());
                self.spawn(async move {
                    Message::Songs { title: "Spotify: Liked songs".into(), result: client.liked_tracks().await }
                });
            }
            SpotifyAction::OpenPlaylist { id, name } => {
                self.selected = Some(id.clone());
                self.spawn(async move {
                    Message::Songs { title: format!("Spotify: {name}"), result: client.playlist_tracks(&id).await }
                });
            }
        }
    }

    /// Searches Spotify's catalog. Needs a sign-in.
    pub fn search(&mut self, query: &str) {
        let Some(client) = self.client.clone().filter(|_| self.is_signed_in()) else {
            self.events.push(SpotifyEvent::Problem("Sign in to Spotify in the Library panel to search it.".into()));
            return;
        };
        let query = query.trim().to_owned();
        self.selected = None;
        self.spawn(async move {
            let title = format!("Spotify: \"{query}\"");
            Message::Songs { title, result: client.search(&query, 30).await }
        });
    }

    /// Takes in finished work and returns what the app should show.
    pub fn drain(&mut self) -> Vec<SpotifyEvent> {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Checked(signed_in) => {
                    self.auth = if signed_in { Auth::SignedIn } else { Auth::SignedOut };
                    if signed_in {
                        self.load_profile();
                    }
                }
                Message::SignedIn(result) => {
                    self.cancel = None;
                    match result {
                        Ok(()) => {
                            self.auth = Auth::SignedIn;
                            self.load_profile();
                        }
                        Err(AuthError::Cancelled) => self.auth = Auth::SignedOut,
                        Err(e) => {
                            self.auth = Auth::SignedOut;
                            self.events.push(SpotifyEvent::Problem(format!("Spotify sign-in failed: {e}")));
                        }
                    }
                }
                Message::Profile(result) => {
                    self.busy = self.busy.saturating_sub(1);
                    match result {
                        Ok((name, playlists)) => {
                            self.name = name;
                            self.playlists = playlists;
                        }
                        Err(e) => self.fail(e),
                    }
                }
                Message::Songs { title, result } => {
                    self.busy = self.busy.saturating_sub(1);
                    match result {
                        Ok(songs) => {
                            let tracks = songs.iter().map(Track::spotify).collect();
                            self.events.push(SpotifyEvent::Songs { title, tracks });
                        }
                        Err(e) => self.fail(e),
                    }
                }
            }
        }
        std::mem::take(&mut self.events)
    }

    fn fail(&mut self, error: SpotifyError) {
        if matches!(error, SpotifyError::Auth(AuthError::ReauthRequired | AuthError::NotSignedIn)) {
            self.auth = Auth::SignedOut;
            self.events.push(SpotifyEvent::Problem("Your Spotify sign-in expired. Sign in again.".into()));
        } else {
            self.events.push(SpotifyEvent::Problem(format!("Spotify: {error}")));
        }
    }

    // ---- drawing ----------------------------------------------------------------

    /// The Spotify section of the sidebar. Returns the choice made, if any.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<SpotifyAction> {
        let mut action = None;
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("SPOTIFY").small().strong().color(theme::text_dim()));
            if self.busy > 0 || matches!(self.auth, Auth::Checking | Auth::SigningIn) {
                ui.spinner();
            }
        });
        ui.add_space(2.0);

        match self.auth {
            Auth::NeedsClientId => self.setup_form(ui),
            Auth::Checking => {}
            Auth::SignedOut => {
                ui.label(RichText::new("Browse your playlists and liked songs.").small().color(theme::text_dim()));
                ui.add_space(4.0);
                let button = egui::Button::new(RichText::new("Sign in with Spotify").strong().color(theme::on_accent()))
                    .fill(theme::accent())
                    .min_size(egui::vec2(ui.available_width(), 32.0));
                if ui.add(button).clicked() {
                    self.sign_in();
                }
                if ui.small_button("Change client ID").clicked() {
                    self.auth = Auth::NeedsClientId;
                }
            }
            Auth::SigningIn => {
                ui.label(RichText::new("Finish signing in in your browser.").small().color(theme::text_dim()));
                if ui.small_button("Cancel").clicked()
                    && let Some(cancel) = &self.cancel
                {
                    cancel.cancel();
                }
            }
            Auth::SignedIn => {
                if !self.name.is_empty() {
                    ui.label(RichText::new(format!("Signed in as {}", self.name)).small().color(theme::text_dim()));
                }
                ui.spacing_mut().item_spacing.y = 2.0;
                if nav_item(ui, "Liked songs", None, self.selected.as_deref() == Some("liked")).clicked() {
                    action = Some(SpotifyAction::OpenLiked);
                }
                for playlist in &self.playlists {
                    let count = playlist.tracks.to_string();
                    let selected = self.selected.as_deref() == Some(playlist.id.as_str());
                    if nav_item(ui, &playlist.name, Some(&count), selected).clicked() {
                        action = Some(SpotifyAction::OpenPlaylist { id: playlist.id.clone(), name: playlist.name.clone() });
                    }
                }
                if ui.small_button("Sign out of Spotify").clicked() {
                    self.sign_out();
                }
            }
        }
        action
    }

    fn setup_form(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Create an app at developer.spotify.com/dashboard with the redirect address below, then paste its Client ID.")
                .small()
                .color(theme::text_dim()),
        );
        ui.add_space(4.0);
        let mut redirect = format!("http://127.0.0.1:{}/callback", ytmusic_core::auth::SPOTIFY_REDIRECT_PORT);
        ui.add(egui::TextEdit::singleline(&mut redirect).desired_width(f32::INFINITY).font(egui::TextStyle::Small));
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.client_id_input)
                .hint_text("Client ID")
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(8, 6)),
        );
        if let Some(error) = &self.input_error {
            ui.label(RichText::new(error).small().color(theme::danger()));
        }
        if ui.button("Save").clicked() {
            let config = SpotifyConfig::new(&self.client_id_input);
            if !config.is_plausible() {
                self.input_error = Some("A Spotify client ID is 32 letters and digits.".to_owned());
            } else if let Err(e) = config.save() {
                self.input_error = Some(format!("Could not save it: {e}"));
            } else {
                self.input_error = None;
                self.configure(&config);
            }
        }
    }
}
