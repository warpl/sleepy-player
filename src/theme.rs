//! Colors and global egui styling.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Vec2, style::HandleShape};

pub const BG: Color32 = Color32::from_rgb(0x0e, 0x0e, 0x10);
pub const PANEL: Color32 = Color32::from_rgb(0x15, 0x15, 0x18);
pub const SURFACE: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x24);
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x31);
pub const STROKE: Color32 = Color32::from_rgb(0x2c, 0x2c, 0x33);
pub const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf5);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x9b, 0x9b, 0xa6);
pub const ACCENT: Color32 = Color32::from_rgb(0xff, 0x3d, 0x57);
pub const DANGER: Color32 = Color32::from_rgb(0xff, 0x7a, 0x7a);

pub const RADIUS: u8 = 8;

pub fn apply(ctx: &egui::Context) {
    let radius = CornerRadius::same(RADIUS);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0, STROKE);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.extreme_bg_color = BG; // text fields
    visuals.faint_bg_color = SURFACE;
    visuals.hyperlink_color = ACCENT;
    visuals.handle_shape = HandleShape::Circle;
    visuals.slider_trailing_fill = true;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, TEXT);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = PANEL;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, STROKE);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    for (state, fill) in [
        (&mut widgets.inactive, SURFACE),
        (&mut widgets.hovered, SURFACE_HOVER),
        (&mut widgets.active, SURFACE_HOVER),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::NONE;
        state.fg_stroke = Stroke::new(1.0, TEXT);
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
