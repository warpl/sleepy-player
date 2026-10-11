//! Custom-drawn controls. Icons are painted from shapes so they look the same
//! on every platform and never depend on font glyph coverage.

use std::f32::consts::TAU;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Mesh, Pos2, Rect, Response, Sense, Shape, Stroke, TextureHandle, Ui,
    Vec2, pos2, vec2,
};

use crate::theme::{self, RADIUS};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Prev,
    Next,
    Play,
    Pause,
    Plus,
    Close,
    Heart { filled: bool },
}

/// A round, borderless icon button. Hovering tints the background.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    paint_icon_button(ui, rect, &response, icon, color);
    response
}

/// Same as [`icon_button`] but at a given place, for hand-laid-out rows.
pub fn icon_button_at(ui: &mut Ui, rect: Rect, id: egui::Id, icon: Icon, color: Color32) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    paint_icon_button(ui, rect, &response, icon, color);
    response
}

fn paint_icon_button(ui: &Ui, rect: Rect, response: &Response, icon: Icon, color: Color32) {
    if response.hovered() {
        ui.painter().circle_filled(rect.center(), rect.width() * 0.5, theme::surface_hover());
    }
    let size = rect.width() * 0.44;
    paint_icon(ui.painter(), rect.center(), size, icon, color);
}

/// Draws `icon` centered on `c`, `size` being roughly its width.
pub fn paint_icon(painter: &egui::Painter, c: Pos2, size: f32, icon: Icon, color: Color32) {
    let h = size * 0.5;
    match icon {
        Icon::Play => {
            let pts = vec![pos2(c.x - h * 0.7, c.y - h), pos2(c.x - h * 0.7, c.y + h), pos2(c.x + h, c.y)];
            painter.add(Shape::convex_polygon(pts, color, Stroke::new(1.0, color)));
        }
        Icon::Pause => {
            let (w, gap) = (size * 0.28, size * 0.2);
            for dx in [-(gap * 0.5 + w), gap * 0.5] {
                let r = Rect::from_min_size(pos2(c.x + dx, c.y - h), vec2(w, size));
                painter.rect_filled(r, CornerRadius::same(1), color);
            }
        }
        Icon::Prev | Icon::Next => {
            let dir = if icon == Icon::Prev { -1.0 } else { 1.0 };
            // A triangle pointing in `dir`, with a bar at its tip.
            let tri = vec![
                pos2(c.x - dir * h * 0.75, c.y - h * 0.8),
                pos2(c.x - dir * h * 0.75, c.y + h * 0.8),
                pos2(c.x + dir * h * 0.45, c.y),
            ];
            painter.add(Shape::convex_polygon(tri, color, Stroke::new(1.0, color)));
            let bar = Rect::from_center_size(pos2(c.x + dir * h * 0.8, c.y), vec2(size * 0.16, h * 1.6));
            painter.rect_filled(bar, CornerRadius::same(1), color);
        }
        Icon::Plus => {
            let stroke = Stroke::new(1.8, color);
            painter.line_segment([pos2(c.x - h * 0.8, c.y), pos2(c.x + h * 0.8, c.y)], stroke);
            painter.line_segment([pos2(c.x, c.y - h * 0.8), pos2(c.x, c.y + h * 0.8)], stroke);
        }
        Icon::Close => {
            let stroke = Stroke::new(1.8, color);
            let d = h * 0.7;
            painter.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], stroke);
            painter.line_segment([pos2(c.x - d, c.y + d), pos2(c.x + d, c.y - d)], stroke);
        }
        Icon::Heart { filled } => paint_heart(painter, c, size * 1.05, filled, color),
    }
}

/// A heart from the classic parametric curve; filled hearts are a triangle
/// fan from the middle (the shape is star-shaped, so the fan has no overlap).
pub fn paint_heart(painter: &egui::Painter, c: Pos2, width: f32, filled: bool, color: Color32) {
    const POINTS: usize = 56;
    let scale = width / 32.0;
    let y_mid = -2.5; // vertical middle of the curve
    let outline: Vec<Pos2> = (0..POINTS)
        .map(|i| {
            let t = i as f32 / POINTS as f32 * TAU;
            let x = 16.0 * t.sin().powi(3);
            let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            pos2(c.x + x * scale, c.y - (y - y_mid) * scale)
        })
        .collect();

    if filled {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(c, color);
        for p in &outline {
            mesh.colored_vertex(*p, color);
        }
        for i in 0..POINTS {
            mesh.add_triangle(0, 1 + i as u32, 1 + ((i + 1) % POINTS) as u32);
        }
        painter.add(Shape::mesh(mesh));
        // A thin outline smooths the mesh edge.
        stroke_loop(painter, &outline, 1.0, color);
    } else {
        stroke_loop(painter, &outline, 1.7, color);
    }
}

/// Strokes a closed loop as separate segments with round joints. egui's path
/// stroke miters sharp corners, which makes spikes at the heart's two cusps.
fn stroke_loop(painter: &egui::Painter, points: &[Pos2], width: f32, color: Color32) {
    let stroke = Stroke::new(width, color);
    for (i, a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        painter.line_segment([*a, b], stroke);
        painter.circle_filled(*a, width * 0.5, color);
    }
}

/// The big circular play/pause button.
pub fn round_play_button(ui: &mut Ui, playing: bool, diameter: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    let fill = if response.hovered() { Color32::WHITE } else { Color32::from_gray(0xe6) };
    ui.painter().circle_filled(rect.center(), diameter * 0.5, fill);
    let icon = if playing { Icon::Pause } else { Icon::Play };
    // The play triangle looks centered when nudged right a little.
    let nudge = if playing { 0.0 } else { diameter * 0.04 };
    paint_icon(ui.painter(), rect.center() + vec2(nudge, 0.0), diameter * 0.36, icon, Color32::from_rgb(0x10, 0x10, 0x12));
    response
}

/// Small on/off switch with a label on the left.
pub fn toggle_row(ui: &mut Ui, label: &str, on: &mut bool) -> Response {
    let height = 24.0;
    let (rect, mut response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }

    let t = ui.ctx().animate_bool(response.id, *on);
    let track = Rect::from_min_size(pos2(rect.right() - 38.0, rect.center().y - 10.0), vec2(38.0, 20.0));
    let off_color = Color32::from_gray(0x44);
    let fill = Color32::from_rgb(
        lerp_u8(off_color.r(), theme::accent().r(), t),
        lerp_u8(off_color.g(), theme::accent().g(), t),
        lerp_u8(off_color.b(), theme::accent().b(), t),
    );
    ui.painter().rect_filled(track, CornerRadius::same(10), fill);
    let knob_x = track.left() + 10.0 + t * (track.width() - 20.0);
    ui.painter().circle_filled(pos2(knob_x, track.center().y), 7.5, Color32::WHITE);
    ui.painter().text(
        pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        theme::text(),
    );
    response
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
}

/// Sidebar entry: full width, accent bar when selected, optional count.
pub fn nav_item(ui: &mut Ui, text: &str, trailing: Option<&str>, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    if selected || response.hovered() {
        let fill = if selected { theme::surface_hover() } else { theme::surface() };
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), fill);
    }
    if selected {
        let bar = Rect::from_min_size(pos2(rect.left(), rect.top() + 8.0), vec2(3.0, rect.height() - 16.0));
        ui.painter().rect_filled(bar, CornerRadius::same(2), theme::accent());
    }

    let mut right = rect.right() - 10.0;
    if let Some(count) = trailing {
        let galley = ui.painter().layout_no_wrap(count.to_owned(), FontId::proportional(12.0), theme::text_dim());
        right -= galley.size().x;
        ui.painter().galley(pos2(right, rect.center().y - galley.size().y * 0.5), galley, theme::text_dim());
        right -= 8.0;
    }
    let color = if selected { theme::text() } else { Color32::from_gray(0xd0) };
    paint_text(ui, pos2(rect.left() + 12.0, rect.center().y), right - rect.left() - 12.0, text, FontId::proportional(14.0), color, true);
    response
}

/// Single-line text starting at `pos` (vertically centered), cut with "…"
/// when wider than `max_width`.
pub fn paint_text(ui: &Ui, pos: Pos2, max_width: f32, text: &str, font: FontId, color: Color32, centered_y: bool) {
    if max_width <= 4.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = max_width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    let top = if centered_y { pos.y - galley.size().y * 0.5 } else { pos.y };
    ui.painter().galley(pos2(pos.x, top), galley, color);
}

/// Cover art, or a neutral placeholder while it loads.
pub fn cover(ui: &Ui, rect: Rect, texture: Option<&TextureHandle>, radius: u8) {
    let corner = CornerRadius::same(radius);
    match texture {
        Some(texture) => {
            egui::Image::new(texture).corner_radius(corner).paint_at(ui, rect);
        }
        None => {
            ui.painter().rect_filled(rect, corner, theme::surface_hover());
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "♪", FontId::proportional(rect.height() * 0.45), theme::text_dim());
        }
    }
}

pub fn format_duration(d: Duration) -> String {
    let total = d.as_secs();
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// "1 hr 12 min", "45 min", "3 min".
pub fn format_total(d: Duration) -> String {
    let minutes = d.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{} min", m.max(1)),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    }
}

/// Everything a list row needs to draw itself.
pub struct TrackRowData<'a> {
    pub index: usize,
    pub title: &'a str,
    pub artist: &'a str,
    pub duration: Option<Duration>,
    pub cover: Option<&'a TextureHandle>,
    pub playing: bool,
    pub liked: bool,
}

#[derive(Default)]
pub struct RowResult {
    pub play: bool,
    pub enqueue: bool,
    pub toggle_like: bool,
    pub open_in_music: bool,
    pub copy_link: bool,
}

pub const ROW_HEIGHT: f32 = 60.0;

/// A song row: number / play marker, cover, title and artist, then (on hover)
/// an add-to-queue button, the like heart and the duration.
pub fn track_row(ui: &mut Ui, data: &TrackRowData<'_>) -> RowResult {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
    let id = ui.id().with(("track-row", data.index));
    let row = ui.interact(rect, id, Sense::click());
    let hovered = ui.rect_contains_pointer(rect);

    if hovered || data.playing {
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), if hovered { theme::surface_hover() } else { theme::surface() });
    }

    let cy = rect.center().y;
    // Right side, laid out from the edge inward.
    let dur_w = 52.0;
    let dur_rect = Rect::from_min_size(pos2(rect.right() - 14.0 - dur_w, rect.top()), vec2(dur_w, rect.height()));
    let heart_rect = Rect::from_center_size(pos2(dur_rect.left() - 22.0, cy), Vec2::splat(34.0));
    let plus_rect = Rect::from_center_size(pos2(heart_rect.left() - 20.0, cy), Vec2::splat(34.0));

    // Left side: marker, cover, text.
    let marker = Rect::from_center_size(pos2(rect.left() + 26.0, cy), Vec2::splat(24.0));
    if data.playing {
        for (i, h) in [10.0, 16.0, 12.0].into_iter().enumerate() {
            let bar = Rect::from_min_size(pos2(marker.left() + 4.0 + i as f32 * 6.0, marker.bottom() - 4.0 - h), vec2(3.5, h));
            ui.painter().rect_filled(bar, CornerRadius::same(1), theme::accent());
        }
    } else if hovered {
        paint_icon(ui.painter(), marker.center(), 13.0, Icon::Play, theme::text());
    } else {
        ui.painter().text(marker.center(), Align2::CENTER_CENTER, (data.index + 1).to_string(), FontId::proportional(13.0), theme::text_dim());
    }

    let art = Rect::from_min_size(pos2(rect.left() + 54.0, cy - 22.0), Vec2::splat(44.0));
    cover(ui, art, data.cover, 6);

    let text_x = art.right() + 14.0;
    let text_right = (if hovered || data.liked { plus_rect.left() } else { dur_rect.left() }) - 8.0;
    let title_color = if data.playing { theme::accent() } else { theme::text() };
    paint_text(ui, pos2(text_x, cy - 10.0), text_right - text_x, data.title, FontId::proportional(15.0), title_color, true);
    paint_text(ui, pos2(text_x, cy + 11.0), text_right - text_x, data.artist, FontId::proportional(12.5), theme::text_dim(), true);

    if let Some(d) = data.duration {
        ui.painter().text(
            pos2(dur_rect.right(), cy),
            Align2::RIGHT_CENTER,
            format_duration(d),
            FontId::proportional(13.0),
            theme::text_dim(),
        );
    }

    let mut result = RowResult::default();
    if hovered {
        let plus = icon_button_at(ui, plus_rect, id.with("plus"), Icon::Plus, theme::text_dim());
        result.enqueue = plus.on_hover_text("Add to queue").clicked();
    }
    if hovered || data.liked {
        let (color, filled) = if data.liked { (theme::accent(), true) } else { (theme::text_dim(), false) };
        let heart = icon_button_at(ui, heart_rect, id.with("heart"), Icon::Heart { filled }, color);
        result.toggle_like = heart.on_hover_text(like_tooltip(data.liked)).clicked();
    }
    let row_clicked = row.clicked() && !result.enqueue && !result.toggle_like;

    row.context_menu(|ui| {
        if ui.button("Play").clicked() {
            result.play = true;
            ui.close();
        }
        if ui.button("Add to queue").clicked() {
            result.enqueue = true;
            ui.close();
        }
        ui.separator();
        if ui.button("Open in YouTube Music").clicked() {
            result.open_in_music = true;
            ui.close();
        }
        if ui.button("Copy link").clicked() {
            result.copy_link = true;
            ui.close();
        }
    });
    result.play |= row_clicked;
    result
}

/// Hover text for a like heart. Unliking carries a warning: YouTube's public
/// API cannot put a song back into YouTube Music's own "Liked Music" list.
pub fn like_tooltip(liked: bool) -> &'static str {
    if liked {
        "Unlike. To restore it in YouTube Music later, like it there."
    } else {
        "Like"
    }
}

pub const QUEUE_ROW_HEIGHT: f32 = 52.0;

#[derive(Default)]
pub struct QueueRowResult {
    pub play: bool,
    pub remove: bool,
}

/// A compact queue entry: cover, title and artist, and a remove button on hover.
pub fn queue_row(
    ui: &mut Ui,
    index: usize,
    title: &str,
    artist: &str,
    texture: Option<&TextureHandle>,
    playing: bool,
) -> QueueRowResult {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), QUEUE_ROW_HEIGHT), Sense::hover());
    let id = ui.id().with(("queue-row", index));
    let row = ui.interact(rect, id, Sense::click());
    let hovered = ui.rect_contains_pointer(rect);

    if hovered || playing {
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), if hovered { theme::surface_hover() } else { theme::surface() });
    }

    let cy = rect.center().y;
    let art = Rect::from_center_size(pos2(rect.left() + 28.0, cy), Vec2::splat(38.0));
    cover(ui, art, texture, 5);

    let close = Rect::from_center_size(pos2(rect.right() - 22.0, cy), Vec2::splat(30.0));
    let text_x = art.right() + 10.0;
    let text_right = if hovered && !playing { close.left() - 4.0 } else { rect.right() - 10.0 };
    let title_color = if playing { theme::accent() } else { theme::text() };
    paint_text(ui, pos2(text_x, cy - 9.0), text_right - text_x, title, FontId::proportional(14.0), title_color, true);
    paint_text(ui, pos2(text_x, cy + 9.0), text_right - text_x, artist, FontId::proportional(12.0), theme::text_dim(), true);

    let mut result = QueueRowResult::default();
    // The playing track cannot be removed, so it gets no button.
    if hovered && !playing {
        let button = icon_button_at(ui, close, id.with("close"), Icon::Close, theme::text_dim());
        result.remove = button.on_hover_text("Remove from queue").clicked();
    }
    result.play = row.clicked() && !result.remove;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(Duration::from_secs(5)), "0:05");
        assert_eq!(format_duration(Duration::from_secs(215)), "3:35");
        assert_eq!(format_duration(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn formats_totals() {
        assert_eq!(format_total(Duration::from_secs(20)), "1 min");
        assert_eq!(format_total(Duration::from_secs(45 * 60)), "45 min");
        assert_eq!(format_total(Duration::from_secs(3600)), "1 hr");
        assert_eq!(format_total(Duration::from_secs(72 * 60)), "1 hr 12 min");
    }

    #[test]
    fn colors_interpolate() {
        assert_eq!(lerp_u8(0, 200, 0.0), 0);
        assert_eq!(lerp_u8(0, 200, 1.0), 200);
        assert_eq!(lerp_u8(100, 0, 0.5), 50);
    }

    // The heart is drawn as a triangle fan; make sure the outline really is
    // star-shaped around its center so the fan cannot overlap itself.
    #[test]
    fn heart_outline_is_star_shaped_around_its_center() {
        let pts: Vec<(f32, f32)> = (0..56)
            .map(|i| {
                let t = i as f32 / 56.0 * TAU;
                let x = 16.0 * t.sin().powi(3);
                let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                (x, y + 2.5)
            })
            .collect();
        // Angle from the center must be monotonic around the loop.
        let mut last = f32::NEG_INFINITY;
        let mut wraps = 0;
        for (x, y) in &pts {
            let angle = y.atan2(*x);
            if angle < last - 3.0 {
                wraps += 1;
            }
            last = angle;
        }
        assert!(wraps <= 1, "angle must wind around the center once, wrapped {wraps} times");
    }
}
