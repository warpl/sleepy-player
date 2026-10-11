//! The Themes window: pick a theme, build your own, share them as JSON.

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, RichText, Sense, Stroke, vec2};

use crate::anim;
use crate::settings::Settings;
use crate::theme::{self, Palette, Theme, ThemeController};

#[derive(Default)]
pub struct ThemeEditor {
    pub open: bool,
    selected: String,
    /// Unsaved edits to the selected custom theme.
    draft: Option<Theme>,
    dirty: bool,
    import_text: String,
    message: Option<String>,
}

/// What the user asked for this frame.
enum Action {
    Activate(String),
    New,
    Duplicate,
    Delete,
    Save,
    CopyJson,
    Import,
}

impl ThemeEditor {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn show(&mut self, ctx: &egui::Context, themes: &mut ThemeController, settings: &mut Settings) {
        if self.selected.is_empty() {
            self.selected = themes.active_id().to_owned();
        }
        let mut open = self.open;
        let mut action = None;

        egui::Window::new("Themes")
            .open(&mut open)
            .default_size([620.0, 470.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(210.0, 400.0), Layout::top_down(Align::Min), |ui| {
                        self.theme_list(ui, themes, &mut action);
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        self.editor(ui, themes, &mut action);
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    let mut animations = settings.animations;
                    if ui.checkbox(&mut animations, "Animations").on_hover_text("Turn off for instant transitions").changed() {
                        settings.animations = animations;
                        anim::set_motion(animations);
                    }
                    ui.checkbox(&mut settings.ambient_glow, "Ambient glow")
                        .on_hover_text("Tint the background with the color of the playing song's cover");
                    if let Some(message) = &self.message {
                        ui.label(RichText::new(message).small().color(theme::text_dim()));
                    }
                });
            });

        // Closing with unsaved edits puts the saved theme back.
        if self.open && !open && self.dirty {
            let id = themes.active_id().to_owned();
            themes.activate(ctx, &id);
            self.draft = None;
            self.dirty = false;
        }
        self.open = open;

        if let Some(action) = action {
            self.apply(ctx, themes, settings, action);
        }
    }

    fn theme_list(&mut self, ui: &mut egui::Ui, themes: &ThemeController, action: &mut Option<Action>) {
        ui.label(RichText::new("Themes").strong());
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for theme in themes.library().themes() {
                let selected = theme.id == self.selected;
                let active = theme.id == themes.active_id();
                if theme_row(ui, theme, selected, active).clicked() {
                    *action = Some(Action::Activate(theme.id.clone()));
                }
            }
            if !themes.library().problems.is_empty() {
                ui.add_space(8.0);
                ui.collapsing("Problems", |ui| {
                    for problem in &themes.library().problems {
                        ui.label(RichText::new(problem).small().color(theme::danger()));
                    }
                });
            }
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui, themes: &mut ThemeController, action: &mut Option<Action>) {
        let selected = themes.library().get(&self.selected).cloned();
        let Some(selected) = selected else {
            ui.label("Pick a theme on the left.");
            return;
        };

        ui.horizontal(|ui| {
            ui.label(RichText::new(&selected.name).size(18.0).strong());
            if selected.builtin {
                ui.label(RichText::new("built in").small().color(theme::text_dim()));
            }
        });
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            if ui.button("New theme").on_hover_text("Start from the colors on screen now").clicked() {
                *action = Some(Action::New);
            }
            if ui.button("Duplicate").clicked() {
                *action = Some(Action::Duplicate);
            }
            if ui.button("Copy JSON").on_hover_text("Copy this theme so you can share it").clicked() {
                *action = Some(Action::CopyJson);
            }
            if !selected.builtin && ui.button("Delete").clicked() {
                *action = Some(Action::Delete);
            }
        });
        ui.add_space(8.0);

        match (&mut self.draft, selected.builtin) {
            (Some(draft), false) => {
                let before = draft.clone();
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(180.0));
                    ui.checkbox(&mut draft.dark, "Dark").on_hover_text("Light themes use a light base style");
                });
                ui.add_space(4.0);
                color_grid(ui, &mut draft.palette);
                if *draft != before {
                    self.dirty = true;
                    themes.preview(ui.ctx(), draft.palette, draft.dark);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let save = egui::Button::new(RichText::new("Save").strong().color(theme::on_accent()))
                        .fill(theme::accent());
                    if ui.add_enabled(self.dirty, save).clicked() {
                        *action = Some(Action::Save);
                    }
                    if self.dirty {
                        ui.label(RichText::new("Unsaved changes, previewing live").small().color(theme::text_dim()));
                    }
                });
            }
            _ => {
                if selected.builtin {
                    ui.label(
                        RichText::new("Built-in themes are read-only. Duplicate one to customize it.")
                            .color(theme::text_dim()),
                    );
                }
                ui.add_space(4.0);
                preview_grid(ui, &selected.palette);
            }
        }

        ui.add_space(10.0);
        ui.collapsing("Import a theme", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.import_text)
                    .hint_text("Paste theme JSON here")
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            if ui.add_enabled(!self.import_text.trim().is_empty(), egui::Button::new("Import")).clicked() {
                *action = Some(Action::Import);
            }
        });
    }

    fn apply(&mut self, ctx: &egui::Context, themes: &mut ThemeController, settings: &mut Settings, action: Action) {
        self.message = None;
        match action {
            Action::Activate(id) => {
                if themes.activate(ctx, &id) {
                    settings.theme = id.clone();
                    self.select(themes, &id);
                }
            }
            Action::New => {
                let name = "My theme";
                let id = themes.library().unique_id(name);
                let theme = Theme { id: id.clone(), name: name.to_owned(), dark: true, palette: theme::palette(), builtin: false };
                self.create(ctx, themes, settings, theme);
            }
            Action::Duplicate => {
                if let Some(source) = themes.library().get(&self.selected).cloned() {
                    let name = format!("{} copy", source.name);
                    let id = themes.library().unique_id(&name);
                    self.create(ctx, themes, settings, Theme { id, name, builtin: false, ..source });
                }
            }
            Action::Delete => {
                let id = self.selected.clone();
                match themes.library_mut().delete_custom(&id) {
                    Ok(()) => {
                        let fallback = "midnight";
                        themes.activate(ctx, fallback);
                        settings.theme = fallback.to_owned();
                        self.select(themes, fallback);
                        self.message = Some("Theme deleted.".to_owned());
                    }
                    Err(e) => self.message = Some(format!("Could not delete: {e}")),
                }
            }
            Action::Save => {
                if let Some(mut draft) = self.draft.clone() {
                    draft.name = draft.name.trim().to_owned();
                    if draft.name.is_empty() {
                        self.message = Some("The theme needs a name.".to_owned());
                        return;
                    }
                    match themes.library_mut().save_custom(draft.clone()) {
                        Ok(()) => {
                            themes.activate(ctx, &draft.id);
                            settings.theme = draft.id.clone();
                            self.draft = Some(draft);
                            self.dirty = false;
                            self.message = Some("Saved.".to_owned());
                        }
                        Err(e) => self.message = Some(format!("Could not save: {e}")),
                    }
                }
            }
            Action::CopyJson => {
                if let Some(theme) = themes.library().get(&self.selected) {
                    ctx.copy_text(theme::export_json(theme));
                    self.message = Some("Theme copied to the clipboard.".to_owned());
                }
            }
            Action::Import => match themes.library_mut().import_json(&self.import_text) {
                Ok(id) => {
                    themes.activate(ctx, &id);
                    settings.theme = id.clone();
                    self.select(themes, &id);
                    self.import_text.clear();
                    self.message = Some("Theme imported.".to_owned());
                }
                Err(e) => self.message = Some(e),
            },
        }
    }

    /// Saves a new custom theme, switches to it and opens it for editing.
    fn create(&mut self, ctx: &egui::Context, themes: &mut ThemeController, settings: &mut Settings, theme: Theme) {
        match themes.library_mut().save_custom(theme.clone()) {
            Ok(()) => {
                themes.activate(ctx, &theme.id);
                settings.theme = theme.id.clone();
                self.select(themes, &theme.id);
            }
            Err(e) => self.message = Some(format!("Could not save: {e}")),
        }
    }

    fn select(&mut self, themes: &ThemeController, id: &str) {
        self.selected = id.to_owned();
        self.draft = themes.library().get(id).filter(|t| !t.builtin).cloned();
        self.dirty = false;
    }
}

/// One entry in the theme list: five color swatches and the name.
fn theme_row(ui: &mut egui::Ui, theme: &Theme, selected: bool, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let hover = anim::fade(ui.ctx(), ("theme-row", &theme.id), response.hovered(), 0.12);
    if selected || hover > 0.0 {
        let fill = if selected { theme::surface_hover() } else { theme::surface().gamma_multiply(hover) };
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
    }

    let p = theme.palette;
    for (i, color) in [p.bg, p.surface, p.accent, p.text, p.stroke].into_iter().enumerate() {
        let swatch = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 8.0 + i as f32 * 11.0, rect.center().y - 7.0),
            vec2(14.0, 14.0),
        );
        ui.painter().rect_filled(swatch, CornerRadius::same(7), color);
        ui.painter().rect_stroke(swatch, CornerRadius::same(7), Stroke::new(1.0, theme::stroke()), egui::StrokeKind::Inside);
    }
    ui.painter().text(
        egui::pos2(rect.left() + 74.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &theme.name,
        egui::FontId::proportional(14.0),
        theme::text(),
    );
    if active {
        // A drawn check mark: the default font has no glyph for one.
        let c = egui::pos2(rect.right() - 16.0, rect.center().y);
        let stroke = Stroke::new(2.0, theme::accent());
        ui.painter().line_segment([c + vec2(-5.0, 0.0), c + vec2(-1.5, 3.5)], stroke);
        ui.painter().line_segment([c + vec2(-1.5, 3.5), c + vec2(5.0, -4.0)], stroke);
    }
    response
}

/// Every color of a palette with a picker.
fn color_grid(ui: &mut egui::Ui, p: &mut Palette) {
    let fields: [(&str, &mut Color32); 10] = [
        ("Background", &mut p.bg),
        ("Panels", &mut p.panel),
        ("Cards", &mut p.surface),
        ("Hover", &mut p.surface_hover),
        ("Borders", &mut p.stroke),
        ("Text", &mut p.text),
        ("Dim text", &mut p.text_dim),
        ("Accent", &mut p.accent),
        ("Errors", &mut p.danger),
        ("Success", &mut p.success),
    ];
    egui::Grid::new("theme-colors").num_columns(4).spacing([16.0, 8.0]).show(ui, |ui| {
        for (i, (label, color)) in fields.into_iter().enumerate() {
            ui.label(label);
            ui.color_edit_button_srgba(color);
            if i % 2 == 1 {
                ui.end_row();
            }
        }
    });
}

/// The same grid, read-only.
fn preview_grid(ui: &mut egui::Ui, p: &Palette) {
    let fields = [
        ("Background", p.bg),
        ("Panels", p.panel),
        ("Cards", p.surface),
        ("Hover", p.surface_hover),
        ("Borders", p.stroke),
        ("Text", p.text),
        ("Dim text", p.text_dim),
        ("Accent", p.accent),
        ("Errors", p.danger),
        ("Success", p.success),
    ];
    egui::Grid::new("theme-preview").num_columns(4).spacing([16.0, 8.0]).show(ui, |ui| {
        for (i, (label, color)) in fields.into_iter().enumerate() {
            ui.label(label);
            let (rect, _) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(5), color);
            ui.painter().rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.0, theme::stroke()), egui::StrokeKind::Inside);
            if i % 2 == 1 {
                ui.end_row();
            }
        }
    });
}
