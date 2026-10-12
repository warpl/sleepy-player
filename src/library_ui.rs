//! Sidebar for Google sign-in and the synced library. It only draws state
//! owned by [`Library`] and forwards clicks to it.

use eframe::egui::{self, CornerRadius, Frame, Margin, RichText};
use ytmusic_core::config::GoogleConfig;
use ytmusic_core::library::{Auth, AuthState, Library, SyncState, View, now_unix};

use crate::theme;
use crate::widgets::{nav_item, toggle_row};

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
    /// `extra` draws more sections under the playlists, inside the same scroll area.
    pub fn ui(&mut self, ui: &mut egui::Ui, library: &mut Library, extra: &mut dyn FnMut(&mut egui::Ui)) {
        ui.label(RichText::new("Library").size(18.0).strong());
        ui.add_space(8.0);

        Frame::new().fill(theme::surface()).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match library.auth_state() {
                AuthState::Unconfigured => self.setup_form(ui, library),
                AuthState::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Checking sign-in…");
                    });
                }
                AuthState::SignedOut => self.signed_out(ui, library),
                AuthState::SigningIn => self.signing_in(ui, library),
                AuthState::SignedIn => self.account(ui, library),
            }
        });

        if let Some(message) = library.message() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(message).small().color(theme::danger())));
        }

        ui.add_space(12.0);
        let mut music_only = library.music_only();
        if toggle_row(ui, "Music only", &mut music_only).changed() {
            library.set_music_only(music_only);
        }
        ui.add_space(10.0);
        self.nav(ui, library, extra);
    }

    fn setup_form(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        ui.label(RichText::new("Set up Google sign-in").strong());
        ui.add_space(2.0);
        ui.label(
            RichText::new("Paste the OAuth client from your Google Cloud project. The README has the steps.")
                .small()
                .color(theme::text_dim()),
        );
        ui.add_space(6.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.client_id)
                .hint_text("Client ID")
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(8, 6)),
        );
        ui.add(
            egui::TextEdit::singleline(&mut self.client_secret)
                .password(true)
                .hint_text("Client secret")
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(8, 6)),
        );

        let config = GoogleConfig::new(&self.client_id, &self.client_secret);
        if !self.client_id.trim().is_empty() && !config.is_plausible() {
            ui.label(RichText::new("That does not look like a client ID.").small().color(theme::danger()));
        }
        ui.add_space(4.0);
        let save = egui::Button::new(RichText::new("Save").strong().color(theme::on_accent()))
            .fill(theme::accent())
            .min_size(egui::vec2(ui.available_width(), 32.0));
        if ui.add_enabled(config.is_plausible(), save).clicked() {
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
            ui.label(RichText::new(error).small().color(theme::danger()));
        }
    }

    fn signed_out(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        ui.label(RichText::new("Sign in to see your playlists and liked songs.").color(theme::text_dim()));
        ui.add_space(6.0);
        let button = egui::Button::new(RichText::new("Sign in with Google").strong().color(theme::on_accent()))
            .fill(theme::accent())
            .min_size(egui::vec2(ui.available_width(), 34.0));
        if ui.add(button).clicked() {
            library.sign_in();
        }
    }

    fn signing_in(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Waiting for the browser…");
        });
        if let Some(url) = library.sign_in_url().map(str::to_owned) {
            ui.add_space(4.0);
            ui.label(RichText::new("Browser did not open? Copy this link:").small().color(theme::text_dim()));
            let mut shown: &str = &url;
            ui.add(egui::TextEdit::singleline(&mut shown).desired_width(f32::INFINITY));
        }
        ui.add_space(4.0);
        if ui.button("Cancel").clicked() {
            library.cancel_sign_in();
        }
    }

    fn account(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        let syncing = library.sync_state() == SyncState::Syncing;

        ui.horizontal(|ui| {
            ui.label(RichText::new("●").color(theme::success()));
            ui.label(RichText::new("Signed in").strong());
        });
        if syncing {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Syncing…").small().color(theme::text_dim()));
            });
        } else {
            let text = match library.snapshot().last_synced {
                Some(then) => format!("Last synced {}", format_ago(now_unix(), then)),
                None => "Not synced yet".to_owned(),
            };
            ui.label(RichText::new(text).small().color(theme::text_dim()));
        }
        if !library.can_like() {
            ui.add_space(2.0);
            ui.label(
                RichText::new("Liking is off. Sign out and sign in again to allow it.").small().color(theme::text_dim()),
            );
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!syncing, egui::Button::new("Sync now")).clicked() {
                library.sync();
            }
            if ui.button("Sign out").on_hover_text("Also clears the offline copy of your library").clicked() {
                library.sign_out();
            }
        });
    }

    fn nav(&mut self, ui: &mut egui::Ui, library: &mut Library, extra: &mut dyn FnMut(&mut egui::Ui)) {
        let mut action = None;
        let view = library.view().clone();
        let snapshot = library.snapshot();

        let nothing = snapshot.playlists.is_empty() && snapshot.liked_count == 0 && snapshot.subscriptions.is_empty();

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;

            if nothing {
                ui.label(RichText::new("Nothing synced yet.").color(theme::text_dim()));
                extra(ui);
                return;
            }
            let liked = snapshot.liked_count.to_string();
            if nav_item(ui, "Liked songs", Some(&liked), view == View::Liked).clicked() {
                action = Some(Nav::Liked);
            }

            if !snapshot.playlists.is_empty() {
                ui.add_space(12.0);
                ui.label(RichText::new("PLAYLISTS").small().strong().color(theme::text_dim()));
                ui.add_space(2.0);
                for playlist in &snapshot.playlists {
                    let selected = matches!(&view, View::Playlist(id) if *id == playlist.id);
                    let count = snapshot.playlist_counts.get(&playlist.id).copied().unwrap_or(0).to_string();
                    if nav_item(ui, &playlist.title, Some(&count), selected).clicked() {
                        action = Some(Nav::Playlist(playlist.id.clone()));
                    }
                }
            }

            if !snapshot.subscriptions.is_empty() {
                ui.add_space(12.0);
                egui::CollapsingHeader::new(
                    RichText::new(format!("SUBSCRIPTIONS ({})", snapshot.subscriptions.len()))
                        .small()
                        .strong()
                        .color(theme::text_dim()),
                )
                .show(ui, |ui| {
                    for channel in &snapshot.subscriptions {
                        ui.add(egui::Label::new(RichText::new(&channel.title).color(theme::text_dim())).truncate());
                    }
                });
            }
            extra(ui);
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
