//! Color palettes, built-in and custom themes, and global egui styling.
//!
//! The active palette lives in a global so every drawing function can read it
//! with [`palette`] (or the shorthand color functions below). Switching themes
//! cross-fades between palettes over a third of a second.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use eframe::egui::{self, Color32, CornerRadius, Stroke, Vec2, style::HandleShape};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::anim;

pub const RADIUS: u8 = 8;
const TRANSITION_SECS: f64 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Behind everything: the song area and text fields.
    pub bg: Color32,
    pub panel: Color32,
    /// Cards, buttons and rows at rest.
    pub surface: Color32,
    pub surface_hover: Color32,
    pub stroke: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub danger: Color32,
    pub success: Color32,
}

impl Palette {
    /// Blends every color in gamma space; `t` of 0 is `self`, 1 is `other`.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let mix = |a: Color32, b: Color32| a.lerp_to_gamma(b, t);
        Self {
            bg: mix(self.bg, other.bg),
            panel: mix(self.panel, other.panel),
            surface: mix(self.surface, other.surface),
            surface_hover: mix(self.surface_hover, other.surface_hover),
            stroke: mix(self.stroke, other.stroke),
            text: mix(self.text, other.text),
            text_dim: mix(self.text_dim, other.text_dim),
            accent: mix(self.accent, other.accent),
            danger: mix(self.danger, other.danger),
            success: mix(self.success, other.success),
        }
    }

    /// Readable text color to put on top of the accent color.
    pub fn on_accent(self) -> Color32 {
        let a = self.accent;
        let luminance = 0.2126 * a.r() as f32 + 0.7152 * a.g() as f32 + 0.0722 * a.b() as f32;
        if luminance > 150.0 { Color32::from_rgb(0x10, 0x10, 0x12) } else { Color32::WHITE }
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const MIDNIGHT: Palette = Palette {
    bg: rgb(0x0e, 0x0e, 0x10),
    panel: rgb(0x15, 0x15, 0x18),
    surface: rgb(0x1f, 0x1f, 0x24),
    surface_hover: rgb(0x2a, 0x2a, 0x31),
    stroke: rgb(0x2c, 0x2c, 0x33),
    text: rgb(0xf2, 0xf2, 0xf5),
    text_dim: rgb(0x9b, 0x9b, 0xa6),
    accent: rgb(0xff, 0x3d, 0x57),
    danger: rgb(0xff, 0x7a, 0x7a),
    success: rgb(0x3f, 0xd1, 0x7a),
};

const DAYLIGHT: Palette = Palette {
    bg: rgb(0xf3, 0xf3, 0xf7),
    panel: rgb(0xff, 0xff, 0xff),
    surface: rgb(0xec, 0xec, 0xf2),
    surface_hover: rgb(0xdf, 0xdf, 0xe8),
    stroke: rgb(0xd5, 0xd5, 0xde),
    text: rgb(0x1b, 0x1b, 0x21),
    text_dim: rgb(0x6a, 0x6a, 0x78),
    accent: rgb(0xe1, 0x1d, 0x48),
    danger: rgb(0xc6, 0x28, 0x28),
    success: rgb(0x1b, 0x9e, 0x55),
};

const OCEAN: Palette = Palette {
    bg: rgb(0x07, 0x12, 0x1c),
    panel: rgb(0x0c, 0x1b, 0x29),
    surface: rgb(0x12, 0x26, 0x3a),
    surface_hover: rgb(0x1a, 0x35, 0x50),
    stroke: rgb(0x1f, 0x3d, 0x5c),
    text: rgb(0xe8, 0xf3, 0xfb),
    text_dim: rgb(0x8f, 0xa9, 0xbd),
    accent: rgb(0x2d, 0xb7, 0xff),
    danger: rgb(0xff, 0x80, 0x80),
    success: rgb(0x3f, 0xd1, 0x9a),
};

const AURORA: Palette = Palette {
    bg: rgb(0x08, 0x13, 0x0f),
    panel: rgb(0x0d, 0x1d, 0x17),
    surface: rgb(0x14, 0x29, 0x1f),
    surface_hover: rgb(0x1c, 0x3a, 0x2c),
    stroke: rgb(0x21, 0x44, 0x2f),
    text: rgb(0xe9, 0xf7, 0xef),
    text_dim: rgb(0x8f, 0xb3, 0xa0),
    accent: rgb(0x3e, 0xe0, 0x8f),
    danger: rgb(0xff, 0x7a, 0x7a),
    success: rgb(0x3e, 0xe0, 0x8f),
};

const SUNSET: Palette = Palette {
    bg: rgb(0x14, 0x0b, 0x10),
    panel: rgb(0x1c, 0x10, 0x17),
    surface: rgb(0x2a, 0x18, 0x22),
    surface_hover: rgb(0x3a, 0x22, 0x2e),
    stroke: rgb(0x45, 0x2a, 0x38),
    text: rgb(0xfb, 0xee, 0xe8),
    text_dim: rgb(0xb8, 0x97, 0x8f),
    accent: rgb(0xff, 0x8a, 0x3d),
    danger: rgb(0xff, 0x6e, 0x6e),
    success: rgb(0x7a, 0xd1, 0x6a),
};

const GRAPHITE: Palette = Palette {
    bg: rgb(0x10, 0x10, 0x10),
    panel: rgb(0x17, 0x17, 0x17),
    surface: rgb(0x22, 0x22, 0x22),
    surface_hover: rgb(0x2e, 0x2e, 0x2e),
    stroke: rgb(0x34, 0x34, 0x34),
    text: rgb(0xee, 0xee, 0xee),
    text_dim: rgb(0x99, 0x99, 0x99),
    accent: rgb(0xe8, 0xe8, 0xe8),
    danger: rgb(0xff, 0x7a, 0x7a),
    success: rgb(0x7a, 0xd1, 0x8a),
};

const NEON: Palette = Palette {
    bg: rgb(0x0a, 0x06, 0x14),
    panel: rgb(0x10, 0x0a, 0x1f),
    surface: rgb(0x1a, 0x10, 0x33),
    surface_hover: rgb(0x26, 0x16, 0x4a),
    stroke: rgb(0x33, 0x20, 0x6a),
    text: rgb(0xf3, 0xea, 0xff),
    text_dim: rgb(0xa5, 0x92, 0xd6),
    accent: rgb(0xff, 0x2b, 0xd6),
    danger: rgb(0xff, 0x6e, 0x8a),
    success: rgb(0x2b, 0xff, 0xc6),
};

static CURRENT: RwLock<Palette> = RwLock::new(MIDNIGHT);

/// The palette being drawn with right now (mid-transition it is a blend).
pub fn palette() -> Palette {
    *CURRENT.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_current(palette: Palette) {
    *CURRENT.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = palette;
}

pub fn bg() -> Color32 {
    palette().bg
}
pub fn panel() -> Color32 {
    palette().panel
}
pub fn surface() -> Color32 {
    palette().surface
}
pub fn surface_hover() -> Color32 {
    palette().surface_hover
}
pub fn stroke() -> Color32 {
    palette().stroke
}
pub fn text() -> Color32 {
    palette().text
}
pub fn text_dim() -> Color32 {
    palette().text_dim
}
pub fn accent() -> Color32 {
    palette().accent
}
pub fn danger() -> Color32 {
    palette().danger
}
pub fn success() -> Color32 {
    palette().success
}
pub fn on_accent() -> Color32 {
    palette().on_accent()
}

// ---- themes ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Stable key: used for saved settings and as the file name of custom themes.
    pub id: String,
    pub name: String,
    /// Dark themes extend egui's dark base styling, light ones its light base.
    pub dark: bool,
    pub palette: Palette,
    pub builtin: bool,
}

fn builtin_themes() -> Vec<Theme> {
    let make = |id: &str, name: &str, dark: bool, palette: Palette| Theme {
        id: id.to_owned(),
        name: name.to_owned(),
        dark,
        palette,
        builtin: true,
    };
    vec![
        make("midnight", "Midnight", true, MIDNIGHT),
        make("daylight", "Daylight", false, DAYLIGHT),
        make("ocean", "Ocean", true, OCEAN),
        make("aurora", "Aurora", true, AURORA),
        make("sunset", "Sunset", true, SUNSET),
        make("graphite", "Graphite", true, GRAPHITE),
        make("neon", "Neon", true, NEON),
    ]
}

/// A color as `#rrggbb` (or `#rrggbbaa`) text in theme files.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hex(Color32);

pub fn parse_hex(text: &str) -> Option<Color32> {
    let digits = text.trim().strip_prefix('#')?;
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |s: &str| u8::from_str_radix(s, 16).ok();
    match digits.len() {
        3 => {
            let nibble = |i: usize| byte(&digits[i..=i]).map(|n| n * 17);
            Some(Color32::from_rgb(nibble(0)?, nibble(1)?, nibble(2)?))
        }
        6 => Some(Color32::from_rgb(byte(&digits[0..2])?, byte(&digits[2..4])?, byte(&digits[4..6])?)),
        8 => Some(Color32::from_rgba_unmultiplied(
            byte(&digits[0..2])?,
            byte(&digits[2..4])?,
            byte(&digits[4..6])?,
            byte(&digits[6..8])?,
        )),
        _ => None,
    }
}

pub fn to_hex(color: Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
}

impl Serialize for Hex {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&to_hex(self.0))
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_hex(&text)
            .map(Hex)
            .ok_or_else(|| serde::de::Error::custom(format!("\"{text}\" is not a color like #1a2b3c")))
    }
}

#[derive(Serialize, Deserialize)]
struct ThemeFile {
    name: String,
    #[serde(default = "default_dark")]
    dark: bool,
    colors: ColorsFile,
}

fn default_dark() -> bool {
    true
}

/// `danger` and `success` are optional so a hand-written theme can stay short.
#[derive(Serialize, Deserialize)]
struct ColorsFile {
    bg: Hex,
    panel: Hex,
    surface: Hex,
    surface_hover: Hex,
    stroke: Hex,
    text: Hex,
    text_dim: Hex,
    accent: Hex,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    danger: Option<Hex>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    success: Option<Hex>,
}

impl ThemeFile {
    fn from_theme(theme: &Theme) -> Self {
        let p = theme.palette;
        Self {
            name: theme.name.clone(),
            dark: theme.dark,
            colors: ColorsFile {
                bg: Hex(p.bg),
                panel: Hex(p.panel),
                surface: Hex(p.surface),
                surface_hover: Hex(p.surface_hover),
                stroke: Hex(p.stroke),
                text: Hex(p.text),
                text_dim: Hex(p.text_dim),
                accent: Hex(p.accent),
                danger: Some(Hex(p.danger)),
                success: Some(Hex(p.success)),
            },
        }
    }

    fn into_palette(self) -> (String, bool, Palette) {
        let c = self.colors;
        let palette = Palette {
            bg: c.bg.0,
            panel: c.panel.0,
            surface: c.surface.0,
            surface_hover: c.surface_hover.0,
            stroke: c.stroke.0,
            text: c.text.0,
            text_dim: c.text_dim.0,
            accent: c.accent.0,
            danger: c.danger.map_or(MIDNIGHT.danger, |h| h.0),
            success: c.success.map_or(MIDNIGHT.success, |h| h.0),
        };
        (self.name, self.dark, palette)
    }
}

/// `"My Theme!"` becomes `"my-theme"`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { "theme".to_owned() } else { trimmed.to_owned() }
}

/// Built-in themes plus the custom ones saved as JSON files in a directory.
pub struct ThemeLibrary {
    themes: Vec<Theme>,
    dir: PathBuf,
    /// Custom theme files that could not be read, with the reason.
    pub problems: Vec<String>,
}

impl ThemeLibrary {
    /// `<config dir>/ytmusic/themes`
    pub fn default_dir() -> PathBuf {
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("themes")
    }

    pub fn load(dir: PathBuf) -> Self {
        let mut themes = builtin_themes();
        let mut problems = Vec::new();

        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();

        for path in files {
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("theme").to_owned();
            match read_theme_file(&path) {
                Ok((name, dark, palette)) => {
                    // A custom file can never replace a built-in or an earlier theme.
                    if themes.iter().all(|t| t.id != id) {
                        themes.push(Theme { id, name, dark, palette, builtin: false });
                    }
                }
                Err(reason) => problems.push(format!("{}: {reason}", path.display())),
            }
        }
        Self { themes, dir, problems }
    }

    pub fn themes(&self) -> &[Theme] {
        &self.themes
    }

    pub fn get(&self, id: &str) -> Option<&Theme> {
        self.themes.iter().find(|t| t.id == id)
    }

    /// An id for a new theme called `name` that collides with nothing.
    pub fn unique_id(&self, name: &str) -> String {
        let base = slug(name);
        if self.get(&base).is_none() {
            return base;
        }
        (2..).map(|n| format!("{base}-{n}")).find(|id| self.get(id).is_none()).expect("endless range")
    }

    /// Adds or replaces a custom theme and writes its file.
    pub fn save_custom(&mut self, theme: Theme) -> std::io::Result<()> {
        assert!(!theme.builtin, "built-in themes are not saved");
        std::fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_string_pretty(&ThemeFile::from_theme(&theme)).map_err(std::io::Error::other)?;
        std::fs::write(self.dir.join(format!("{}.json", theme.id)), json)?;
        match self.themes.iter_mut().find(|t| t.id == theme.id) {
            Some(existing) => *existing = theme,
            None => self.themes.push(theme),
        }
        Ok(())
    }

    pub fn delete_custom(&mut self, id: &str) -> std::io::Result<()> {
        if self.get(id).is_some_and(|t| t.builtin) {
            return Ok(());
        }
        match std::fs::remove_file(self.dir.join(format!("{id}.json"))) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.themes.retain(|t| t.id != id);
        Ok(())
    }

    /// Adds a theme from pasted JSON (the format [`export_json`] writes).
    /// Returns the id of the new theme.
    pub fn import_json(&mut self, json: &str) -> Result<String, String> {
        let file: ThemeFile = serde_json::from_str(json).map_err(|e| format!("not a valid theme: {e}"))?;
        let (name, dark, palette) = file.into_palette();
        let name = name.trim();
        if name.is_empty() {
            return Err("the theme needs a name".to_owned());
        }
        let id = self.unique_id(name);
        let theme = Theme { id: id.clone(), name: name.to_owned(), dark, palette, builtin: false };
        self.save_custom(theme).map_err(|e| format!("could not save the theme: {e}"))?;
        Ok(id)
    }
}

pub fn export_json(theme: &Theme) -> String {
    serde_json::to_string_pretty(&ThemeFile::from_theme(theme)).unwrap_or_default()
}

fn read_theme_file(path: &Path) -> Result<(String, bool, Palette), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let file: ThemeFile = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(file.into_palette())
}

// ---- applying and animating -------------------------------------------------

/// Owns the theme list and the active theme, and blends between palettes.
pub struct ThemeController {
    library: ThemeLibrary,
    active: String,
    from: Palette,
    to: Palette,
    dark: bool,
    /// egui time at which the current transition began.
    started: f64,
    applied: Option<(Palette, bool)>,
}

impl ThemeController {
    pub fn new(library: ThemeLibrary, active_id: &str, ctx: &egui::Context) -> Self {
        let theme = library.get(active_id).or_else(|| library.get("midnight")).cloned().expect("midnight exists");
        let mut controller = Self {
            library,
            active: theme.id.clone(),
            from: theme.palette,
            to: theme.palette,
            dark: theme.dark,
            started: f64::NEG_INFINITY,
            applied: None,
        };
        controller.tick(ctx);
        controller
    }

    pub fn active_id(&self) -> &str {
        &self.active
    }

    pub fn library(&self) -> &ThemeLibrary {
        &self.library
    }

    pub fn library_mut(&mut self) -> &mut ThemeLibrary {
        &mut self.library
    }

    /// Switches to a theme, fading from the colors currently on screen.
    pub fn activate(&mut self, ctx: &egui::Context, id: &str) -> bool {
        let Some(theme) = self.library.get(id).cloned() else {
            return false;
        };
        self.begin(ctx, theme.palette, theme.dark);
        self.active = theme.id;
        true
    }

    /// Shows unsaved edits right away, without a fade.
    pub fn preview(&mut self, ctx: &egui::Context, palette: Palette, dark: bool) {
        self.from = palette;
        self.to = palette;
        self.dark = dark;
        self.started = f64::NEG_INFINITY;
        self.tick(ctx);
    }

    fn begin(&mut self, ctx: &egui::Context, to: Palette, dark: bool) {
        self.from = palette();
        self.to = to;
        self.dark = dark;
        self.started = ctx.input(|i| i.time);
        if !anim::motion_enabled() {
            self.started = f64::NEG_INFINITY;
        }
        self.tick(ctx);
    }

    /// Call once per frame.
    pub fn tick(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let progress = ((now - self.started) / TRANSITION_SECS).clamp(0.0, 1.0) as f32;
        let current = self.from.lerp(self.to, anim::ease_in_out_cubic(progress));

        if self.applied != Some((current, self.dark)) {
            set_current(current);
            apply_visuals(ctx, &current, self.dark);
            self.applied = Some((current, self.dark));
        }
        if progress < 1.0 {
            ctx.request_repaint();
        }
    }
}

/// Maps a palette onto egui's global style.
pub fn apply_visuals(ctx: &egui::Context, p: &Palette, dark: bool) {
    let radius = CornerRadius::same(RADIUS);

    let mut visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visuals.panel_fill = p.panel;
    visuals.window_fill = p.surface;
    visuals.window_stroke = Stroke::new(1.0, p.stroke);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.extreme_bg_color = p.bg; // text fields
    visuals.faint_bg_color = p.surface;
    visuals.hyperlink_color = p.accent;
    visuals.handle_shape = HandleShape::Circle;
    visuals.slider_trailing_fill = true;
    visuals.selection.bg_fill = p.accent;
    visuals.selection.stroke = Stroke::new(1.0, p.on_accent());
    visuals.override_text_color = Some(p.text);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = p.panel;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.stroke);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    for (state, fill) in [
        (&mut widgets.inactive, p.surface),
        (&mut widgets.hovered, p.surface_hover),
        (&mut widgets.active, p.surface_hover),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::NONE;
        state.fg_stroke = Stroke::new(1.0, p.text);
        state.corner_radius = radius;
    }
    widgets.noninteractive.corner_radius = radius;
    widgets.hovered.expansion = 0.0;
    widgets.active.expansion = 0.0;

    ctx.all_styles_mut(move |style| {
        style.visuals = visuals.clone();
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.slider_rail_height = 4.0;
        style.spacing.scroll.floating = true;
    });
}

impl fmt::Display for Theme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ytmusic-themes-{}-{name}", std::process::id()))
    }

    fn custom(id: &str, name: &str) -> Theme {
        Theme { id: id.into(), name: name.into(), dark: true, palette: OCEAN, builtin: false }
    }

    #[test]
    fn hex_colors_parse_and_format() {
        assert_eq!(parse_hex("#ff3d57"), Some(Color32::from_rgb(0xff, 0x3d, 0x57)));
        assert_eq!(parse_hex(" #FFF "), Some(Color32::from_rgb(255, 255, 255)));
        assert_eq!(parse_hex("#00000080"), Some(Color32::from_rgba_unmultiplied(0, 0, 0, 0x80)));
        assert_eq!(to_hex(Color32::from_rgb(1, 2, 3)), "#010203");
        for bad in ["", "ff3d57", "#ff3d5", "#gg0000", "#12345678a", "red"] {
            assert_eq!(parse_hex(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn lerp_hits_both_ends_and_the_middle() {
        assert_eq!(MIDNIGHT.lerp(DAYLIGHT, 0.0), MIDNIGHT);
        assert_eq!(MIDNIGHT.lerp(DAYLIGHT, 1.0), DAYLIGHT);
        let mid = MIDNIGHT.lerp(DAYLIGHT, 0.5);
        assert!(mid.bg.r() > MIDNIGHT.bg.r() && mid.bg.r() < DAYLIGHT.bg.r());
    }

    #[test]
    fn text_on_accent_stays_readable() {
        assert_eq!(MIDNIGHT.on_accent(), Color32::WHITE); // red accent
        assert_ne!(GRAPHITE.on_accent(), Color32::WHITE); // near-white accent
        assert_ne!(AURORA.on_accent(), Color32::WHITE); // bright green accent
    }

    #[test]
    fn slugs_are_file_name_safe() {
        assert_eq!(slug("My Theme!"), "my-theme");
        assert_eq!(slug("  --Ocean  Blue--  "), "ocean-blue");
        assert_eq!(slug("日本語"), "theme");
        assert_eq!(slug("../../etc/passwd"), "etc-passwd");
    }

    #[test]
    fn builtin_themes_have_unique_ids() {
        let themes = builtin_themes();
        let ids: std::collections::HashSet<_> = themes.iter().map(|t| &t.id).collect();
        assert_eq!(ids.len(), themes.len());
        assert!(themes.iter().any(|t| !t.dark), "a light theme exists");
    }

    #[test]
    fn custom_themes_round_trip_through_files() {
        let dir = temp_dir("roundtrip");
        let mut library = ThemeLibrary::load(dir.clone());
        library.save_custom(custom("my-ocean", "My Ocean")).unwrap();

        let reloaded = ThemeLibrary::load(dir.clone());
        let theme = reloaded.get("my-ocean").expect("saved theme is found");
        assert_eq!((theme.name.as_str(), theme.palette, theme.builtin), ("My Ocean", OCEAN, false));
        assert!(reloaded.problems.is_empty());

        let mut reloaded = reloaded;
        reloaded.delete_custom("my-ocean").unwrap();
        assert!(reloaded.get("my-ocean").is_none());
        assert!(ThemeLibrary::load(dir.clone()).get("my-ocean").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn broken_files_are_reported_not_fatal() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("bad.json"), "{nope").unwrap();
        std::fs::write(dir.join("badcolor.json"), r##"{"name":"X","colors":{"bg":"#zzz"}}"##).unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();

        let library = ThemeLibrary::load(dir.clone());
        assert_eq!(library.problems.len(), 2, "{:?}", library.problems);
        assert_eq!(library.themes().len(), builtin_themes().len());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_custom_file_cannot_replace_a_built_in_theme() {
        let dir = temp_dir("shadow");
        std::fs::create_dir_all(&dir).unwrap();
        let mut sneaky = custom("midnight", "Not Midnight");
        sneaky.palette = DAYLIGHT;
        std::fs::write(dir.join("midnight.json"), export_json(&sneaky)).unwrap();

        let library = ThemeLibrary::load(dir.clone());
        assert_eq!(library.get("midnight").unwrap().palette, MIDNIGHT);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn minimal_hand_written_themes_work() {
        let json = r##"{"name":"Tiny","colors":{"bg":"#000","panel":"#111","surface":"#222",
            "surface_hover":"#333","stroke":"#444","text":"#fff","text_dim":"#aaa","accent":"#0f0"}}"##;
        let mut library = ThemeLibrary::load(temp_dir("tiny"));
        let id = library.import_json(json).unwrap();
        let theme = library.get(&id).unwrap();
        assert!(theme.dark);
        assert_eq!(theme.palette.danger, MIDNIGHT.danger, "optional colors fall back");
        assert_eq!(theme.palette.accent, Color32::from_rgb(0, 255, 0));
        let _ = library.delete_custom(&id);
    }

    #[test]
    fn imports_get_fresh_ids_and_bad_input_is_rejected() {
        let dir = temp_dir("import");
        let mut library = ThemeLibrary::load(dir.clone());
        let json = export_json(&custom("x", "Midnight")); // the name collides with a built-in
        let first = library.import_json(&json).unwrap();
        let second = library.import_json(&json).unwrap();
        assert_eq!((first.as_str(), second.as_str()), ("midnight-2", "midnight-3"));

        assert!(library.import_json("not json").is_err());
        assert!(library.import_json(&json.replace("Midnight", "  ")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn built_in_themes_cannot_be_deleted() {
        let mut library = ThemeLibrary::load(temp_dir("nodelete"));
        library.delete_custom("midnight").unwrap();
        assert!(library.get("midnight").is_some());
    }
}
