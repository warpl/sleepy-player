//! Sidebar for Google sign-in and the synced library. It only draws state
//! owned by [`Library`] and forwards clicks to it.

use eframe::egui::{self, Color32, RichText};
use ytmusic_core::config::GoogleConfig;
use ytmusic_core::library::{Auth, AuthState, Library, SyncState, View, now_unix};

#[derive(Default)]
pub struct LibraryPanel {
    client_id: String,
    client_secret: String,
    config_error: Option<String>,
}

enum Nav {
    Liked,
    Playlist(String),
}

impl LibraryPanel {
    pub fn ui(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        ui.add_space(6.0);
        ui.heading("Library");
        ui.separator();

        match library.auth_state() {
            AuthState::Unconfigured => self.setup_form(ui, library),
            AuthState::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Checking sign-in…");
                });
            }
            AuthState::SignedOut => {
                if ui.button("Sign in with Google").clicked() {
                    library.sign_in();
                }
            }
            AuthState::SigningIn => self.signing_in(ui, library),
            AuthState::SignedIn => self.account(ui, library),
        }

        if let Some(message) = library.message() {
            ui.add_space(4.0);
            ui.colored_label(Color32::LIGHT_RED, message);
        }

        ui.separator();
        self.nav(ui, library);
    }

    fn setup_form(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        ui.label("Signing in with Google needs an OAuth client ID.");
        ui.label(
            RichText::new("Create a \"Desktop app\" client in the Google Cloud Console; the README explains how.")
                .small()
                .weak(),
        );
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.client_id)
                .hint_text("Client ID (….apps.googleusercontent.com)")
                .desired_width(f32::INFINITY),
        );
        ui.add(
            egui::TextEdit::singleline(&mut self.client_secret)
                .password(true)
                .hint_text("Client secret")
                .desired_width(f32::INFINITY),
        );

        let config = GoogleConfig::new(&self.client_id, &self.client_secret);
        if !self.client_id.trim().is_empty() && !config.is_plausible() {
            ui.label(RichText::new("That does not look like a client ID.").small().color(Color32::LIGHT_RED));
        }
        if ui.add_enabled(config.is_plausible(), egui::Button::new("Save")).clicked() {
            match config.save() {
                Ok(()) => {
                    self.config_error = None;
                    self.client_secret.clear();
                    library.configure(Some(Auth::from_config(&config)));
                }
                Err(e) => self.config_error = Some(format!("Could not save the settings: {e}")),
            }
        }
        if let Some(error) = &self.config_error {
            ui.colored_label(Color32::LIGHT_RED, error);
        }
    }

    fn signing_in(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Waiting for the browser…");
        });
        if let Some(url) = library.sign_in_url().map(str::to_owned) {
            ui.label(RichText::new("Browser did not open? Copy this link:").small().weak());
            let mut shown: &str = &url;
            ui.add(egui::TextEdit::singleline(&mut shown).desired_width(f32::INFINITY));
        }
        if ui.button("Cancel").clicked() {
            library.cancel_sign_in();
        }
    }

    fn account(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        let syncing = library.sync_state() == SyncState::Syncing;
        ui.horizontal(|ui| {
            if ui.add_enabled(!syncing, egui::Button::new("Sync now")).clicked() {
                library.sync();
            }
            if ui.button("Sign out").on_hover_text("Also clears the offline copy of your library").clicked() {
                library.sign_out();
            }
        });

        if syncing {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Syncing…");
            });
        } else {
            let text = match library.snapshot().last_synced {
                Some(then) => format!("Last synced {}", format_ago(now_unix(), then)),
                None => "Not synced yet".to_owned(),
            };
            ui.label(RichText::new(text).small().weak());
        }
    }

    fn nav(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        let mut action = None;
        let view = library.view().clone();
        let snapshot = library.snapshot();

        if snapshot.playlists.is_empty() && snapshot.liked_count == 0 && snapshot.subscriptions.is_empty() {
            ui.label(RichText::new("Nothing synced yet.").weak());
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            let liked = format!("Liked videos ({})", snapshot.liked_count);
            if ui.selectable_label(view == View::Liked, liked).clicked() {
                action = Some(Nav::Liked);
            }

            if !snapshot.playlists.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("PLAYLISTS").small().strong().weak());
                for playlist in &snapshot.playlists {
                    let selected = matches!(&view, View::Playlist(id) if *id == playlist.id);
                    let label = format!("{} ({})", playlist.title, playlist.item_count);
                    if ui.selectable_label(selected, label).clicked() {
                        action = Some(Nav::Playlist(playlist.id.clone()));
                    }
                }
            }

            if !snapshot.subscriptions.is_empty() {
                ui.add_space(8.0);
                egui::CollapsingHeader::new(format!("Subscriptions ({})", snapshot.subscriptions.len()))
                    .show(ui, |ui| {
                        for channel in &snapshot.subscriptions {
                            ui.label(&channel.title);
                        }
                    });
            }
        });

        match action {
            Some(Nav::Liked) => library.open_liked(),
            Some(Nav::Playlist(id)) => library.open_playlist(&id),
            None => {}
        }
    }
}

/// "just now", "5 min ago", "3 h ago", "2 d ago".
pub fn format_ago(now: u64, then: u64) -> String {
    match now.saturating_sub(then) {
        0..=59 => "just now".to_owned(),
        secs @ 60..=3599 => format!("{} min ago", secs / 60),
        secs @ 3600..=86_399 => format!("{} h ago", secs / 3600),
        secs => format!("{} d ago", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_relative_times() {
        assert_eq!(format_ago(1000, 1000), "just now");
        assert_eq!(format_ago(1059, 1000), "just now");
        assert_eq!(format_ago(1000 + 300, 1000), "5 min ago");
        assert_eq!(format_ago(1000 + 7200, 1000), "2 h ago");
        assert_eq!(format_ago(1000 + 3 * 86_400, 1000), "3 d ago");
    }

    #[test]
    fn a_future_timestamp_does_not_underflow() {
        assert_eq!(format_ago(10, 5000), "just now");
    }
}
