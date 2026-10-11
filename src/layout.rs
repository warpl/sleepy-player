//! The window layout: where each panel lives, and the geometry for dragging,
//! docking and resizing them. Nothing here draws anything, so all of it is
//! unit tested.
//!
//! There are five panels. Each is either docked to a side of the window (or
//! the center), or floating as a free window. Docked panels on the same side
//! sit next to each other in `order`, the first being outermost.

use std::collections::BTreeMap;

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

pub const MIN_FLOAT: Vec2 = vec2(220.0, 140.0);
/// Pixels of a floating window's title bar that must stay on screen.
const KEEP_VISIBLE: f32 = 80.0;
const TITLE_BAR: f32 = 30.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum PanelId {
    Library,
    Songs,
    Queue,
    Player,
    Video,
}

impl PanelId {
    pub const ALL: [PanelId; 5] = [PanelId::Library, PanelId::Songs, PanelId::Queue, PanelId::Player, PanelId::Video];

    pub fn title(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::Songs => "Songs",
            Self::Queue => "Up next",
            Self::Player => "Player",
            Self::Video => "Video",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Dock {
    Left,
    Right,
    Top,
    Bottom,
    /// Fills whatever space the side panels leave.
    Center,
}

impl Dock {
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Center => "Center",
        }
    }

    pub fn is_horizontal_strip(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// A rectangle as plain numbers, so it serializes without egui types.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Frame4 {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Frame4 {
    pub fn rect(self) -> Rect {
        Rect::from_min_size(pos2(self.x, self.y), vec2(self.w, self.h))
    }
}

impl From<Rect> for Frame4 {
    fn from(r: Rect) -> Self {
        Self { x: r.min.x, y: r.min.y, w: r.width(), h: r.height() }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct PanelState {
    /// Where the panel docks, and where it returns to after floating.
    pub dock: Dock,
    pub floating: bool,
    pub visible: bool,
    /// Width of a left or right panel, height of a top or bottom one.
    pub size: f32,
    /// The window rectangle used while floating.
    pub float: Frame4,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub panels: BTreeMap<PanelId, PanelState>,
    /// Docked panels are laid out in this order within a side.
    pub order: Vec<PanelId>,
    /// Hides the drag handles so panels cannot be moved by accident.
    pub locked: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self::classic()
    }
}

fn state(dock: Dock, size: f32, float: Frame4) -> PanelState {
    PanelState { dock, floating: false, visible: true, size, float }
}

fn frame(x: f32, y: f32, w: f32, h: f32) -> Frame4 {
    Frame4 { x, y, w, h }
}

impl Layout {
    /// Library left, queue right, player along the bottom.
    pub fn classic() -> Self {
        let mut panels = BTreeMap::new();
        panels.insert(PanelId::Library, state(Dock::Left, 252.0, frame(40.0, 90.0, 280.0, 520.0)));
        panels.insert(PanelId::Songs, state(Dock::Center, 0.0, frame(340.0, 90.0, 560.0, 520.0)));
        panels.insert(PanelId::Queue, state(Dock::Right, 312.0, frame(920.0, 90.0, 300.0, 520.0)));
        panels.insert(PanelId::Player, state(Dock::Bottom, 96.0, frame(300.0, 560.0, 640.0, 150.0)));
        // The video starts hidden, as a window; turn it on from the Layout
        // menu or the Video button.
        let mut video = state(Dock::Right, 312.0, frame(760.0, 360.0, 460.0, 300.0));
        video.floating = true;
        video.visible = false;
        panels.insert(PanelId::Video, video);
        Self { panels, order: PanelId::ALL.to_vec(), locked: false }
    }

    /// Just the songs and the player.
    pub fn focus() -> Self {
        let mut layout = Self::classic();
        layout.panel_mut(PanelId::Library).visible = false;
        layout.panel_mut(PanelId::Queue).visible = false;
        layout
    }

    /// The classic layout with the sidebars swapped.
    pub fn mirrored() -> Self {
        let mut layout = Self::classic();
        layout.panel_mut(PanelId::Library).dock = Dock::Right;
        layout.panel_mut(PanelId::Queue).dock = Dock::Left;
        layout
    }

    /// Everything but the songs floats over the song area.
    pub fn floating_studio() -> Self {
        let mut layout = Self::classic();
        layout.panel_mut(PanelId::Library).floating = true;
        layout.panel_mut(PanelId::Library).float = frame(30.0, 100.0, 270.0, 480.0);
        layout.panel_mut(PanelId::Queue).floating = true;
        layout.panel_mut(PanelId::Queue).float = frame(900.0, 100.0, 300.0, 480.0);
        layout
    }

    /// The built-in layouts, by name.
    pub fn presets() -> Vec<(&'static str, Layout)> {
        vec![
            ("Classic", Self::classic()),
            ("Focus", Self::focus()),
            ("Mirrored", Self::mirrored()),
            ("Floating", Self::floating_studio()),
        ]
    }

    pub fn panel(&self, id: PanelId) -> &PanelState {
        &self.panels[&id]
    }

    pub fn panel_mut(&mut self, id: PanelId) -> &mut PanelState {
        self.panels.get_mut(&id).expect("every panel has a state")
    }

    /// Visible, docked panels on `side`, outermost first.
    #[cfg(test)]
    pub fn docked_on(&self, side: Dock) -> Vec<PanelId> {
        self.order
            .iter()
            .copied()
            .filter(|id| {
                let p = self.panel(*id);
                p.visible && !p.floating && p.dock == side
            })
            .collect()
    }

    /// Docked panels on `side` whether or not they are visible, so a panel
    /// that was just hidden can still be drawn while it fades out.
    pub fn docked_any(&self, side: Dock) -> Vec<PanelId> {
        self.order
            .iter()
            .copied()
            .filter(|id| {
                let p = self.panel(*id);
                !p.floating && p.dock == side
            })
            .collect()
    }

    /// Floating panels whether or not they are visible, back to front.
    pub fn floating_any(&self) -> Vec<PanelId> {
        self.order.iter().copied().filter(|id| self.panel(*id).floating).collect()
    }

    /// Visible floating panels, back to front.
    pub fn floating(&self) -> Vec<PanelId> {
        self.order.iter().copied().filter(|id| self.panel(*id).visible && self.panel(*id).floating).collect()
    }

    /// Docks `id` on `side`. Only one panel can be the center: any other
    /// center panel is let go as a floating window.
    pub fn dock(&mut self, id: PanelId, side: Dock) {
        if side == Dock::Center {
            for other in PanelId::ALL {
                let p = self.panel_mut(other);
                if other != id && !p.floating && p.dock == Dock::Center {
                    p.floating = true;
                }
            }
        }
        let default_size = default_size(side);
        let p = self.panel_mut(id);
        p.floating = false;
        p.visible = true;
        // A panel moving between a side strip and a column needs a fresh size.
        if p.dock.is_horizontal_strip() != side.is_horizontal_strip() || p.size <= 0.0 {
            p.size = default_size;
        }
        p.dock = side;
        self.bring_to_front(id);
    }

    /// Lets `id` float as a window at `rect`.
    pub fn float(&mut self, id: PanelId, rect: Rect) {
        let p = self.panel_mut(id);
        p.floating = true;
        p.visible = true;
        p.float = rect.into();
        self.bring_to_front(id);
    }

    /// Moves `id` last in `order`: outermost-last among docked panels on its
    /// side, topmost among floating ones.
    pub fn bring_to_front(&mut self, id: PanelId) {
        self.order.retain(|p| *p != id);
        self.order.push(id);
    }

    /// Repairs a layout read from a file: every panel present once, sane
    /// sizes, windows on screen, and at most one center panel.
    pub fn sanitize(&mut self, screen: Vec2) {
        let defaults = Self::classic();
        for id in PanelId::ALL {
            self.panels.entry(id).or_insert_with(|| defaults.panel(id).clone());
        }
        let mut seen = std::collections::HashSet::new();
        self.order.retain(|id| seen.insert(*id));
        for id in PanelId::ALL {
            if !self.order.contains(&id) {
                self.order.push(id);
            }
        }

        for id in PanelId::ALL {
            let fallback = defaults.panel(id).clone();
            let p = self.panel_mut(id);
            if !p.size.is_finite() {
                p.size = fallback.size;
            }
            p.size = match p.dock {
                Dock::Left | Dock::Right => p.size.clamp(160.0, 640.0),
                Dock::Top | Dock::Bottom => p.size.clamp(56.0, 480.0),
                Dock::Center => p.size,
            };
            let f = p.float;
            let valid = [f.x, f.y, f.w, f.h].iter().all(|v| v.is_finite());
            p.float = if valid { clamp_float(f.rect(), screen).into() } else { fallback.float };
        }

        // More than one center panel: keep the first, float the rest.
        let mut center_taken = false;
        for id in self.order.clone() {
            let p = self.panel_mut(id);
            if !p.floating && p.dock == Dock::Center {
                if center_taken {
                    p.floating = true;
                }
                center_taken = true;
            }
        }
    }
}

fn default_size(side: Dock) -> f32 {
    match side {
        Dock::Left => 252.0,
        Dock::Right => 312.0,
        Dock::Top | Dock::Bottom => 96.0,
        Dock::Center => 0.0,
    }
}

/// A saved layout the user named.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct NamedLayout {
    pub name: String,
    pub layout: Layout,
}

// ---- geometry -----------------------------------------------------------

/// Which dock zone the pointer is in while a panel is dragged: a band along
/// each edge, or the middle of the window.
pub fn dock_zone_at(area: Rect, pointer: Pos2) -> Option<Dock> {
    if !area.contains(pointer) {
        return None;
    }
    let (w, h) = (area.width(), area.height());
    let (dx, dy) = (pointer.x - area.left(), pointer.y - area.top());
    let (edge_x, edge_y) = ((w * 0.12).clamp(40.0, 180.0), (h * 0.14).clamp(40.0, 140.0));

    if dx < edge_x {
        Some(Dock::Left)
    } else if dx > w - edge_x {
        Some(Dock::Right)
    } else if dy < edge_y {
        Some(Dock::Top)
    } else if dy > h - edge_y {
        Some(Dock::Bottom)
    } else if (0.3..0.7).contains(&(dx / w)) && (0.3..0.7).contains(&(dy / h)) {
        Some(Dock::Center)
    } else {
        None
    }
}

/// The preview rectangle shown for a dock zone.
pub fn zone_rect(area: Rect, zone: Dock) -> Rect {
    let (w, h) = (area.width(), area.height());
    match zone {
        Dock::Left => Rect::from_min_size(area.min, vec2((w * 0.28).clamp(200.0, 360.0), h)),
        Dock::Right => {
            let width = (w * 0.28).clamp(200.0, 360.0);
            Rect::from_min_size(pos2(area.right() - width, area.top()), vec2(width, h))
        }
        Dock::Top => Rect::from_min_size(area.min, vec2(w, (h * 0.22).clamp(80.0, 200.0))),
        Dock::Bottom => {
            let height = (h * 0.22).clamp(80.0, 200.0);
            Rect::from_min_size(pos2(area.left(), area.bottom() - height), vec2(w, height))
        }
        Dock::Center => Rect::from_center_size(area.center(), vec2(w * 0.5, h * 0.5)),
    }
}

/// Keeps a floating window usable: not smaller than [`MIN_FLOAT`], and with
/// enough of its title bar on screen to grab it again.
pub fn clamp_float(rect: Rect, screen: Vec2) -> Rect {
    let size = vec2(rect.width().max(MIN_FLOAT.x).min(screen.x.max(MIN_FLOAT.x)), rect.height().max(MIN_FLOAT.y).min(screen.y.max(MIN_FLOAT.y)));
    let min_x = KEEP_VISIBLE - size.x;
    let max_x = (screen.x - KEEP_VISIBLE).max(min_x);
    let min_y = 0.0;
    let max_y = (screen.y - TITLE_BAR).max(min_y);
    let x = rect.min.x.clamp(min_x, max_x);
    let y = rect.min.y.clamp(min_y, max_y);
    Rect::from_min_size(pos2(x, y), size)
}

/// Which edges of a window a resize handle moves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Edges {
    pub const fn new(left: bool, right: bool, top: bool, bottom: bool) -> Self {
        Self { left, right, top, bottom }
    }
}

/// `rect` as it was when the drag began, resized by moving the pointer
/// `delta` from where it started. The opposite edges stay put, and the result
/// never gets smaller than [`MIN_FLOAT`].
pub fn resize(rect: Rect, edges: Edges, delta: Vec2) -> Rect {
    let mut r = rect;
    if edges.left {
        r.min.x = (rect.min.x + delta.x).min(rect.max.x - MIN_FLOAT.x);
    }
    if edges.right {
        r.max.x = (rect.max.x + delta.x).max(rect.min.x + MIN_FLOAT.x);
    }
    if edges.top {
        r.min.y = (rect.min.y + delta.y).min(rect.max.y - MIN_FLOAT.y);
    }
    if edges.bottom {
        r.max.y = (rect.max.y + delta.y).max(rect.min.y + MIN_FLOAT.y);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Vec2 = vec2(1200.0, 800.0);

    fn area() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), SCREEN)
    }

    #[test]
    fn the_classic_layout_matches_the_original_arrangement() {
        let l = Layout::classic();
        assert_eq!(l.docked_on(Dock::Left), [PanelId::Library]);
        assert_eq!(l.docked_on(Dock::Right), [PanelId::Queue]);
        assert_eq!(l.docked_on(Dock::Bottom), [PanelId::Player]);
        assert_eq!(l.docked_on(Dock::Center), [PanelId::Songs]);
        assert!(l.floating().is_empty());
    }

    #[test]
    fn every_preset_is_valid_as_it_is() {
        for (name, preset) in Layout::presets() {
            let mut fixed = preset.clone();
            fixed.sanitize(SCREEN);
            assert_eq!(fixed.panels.len(), PanelId::ALL.len(), "{name}");
            assert!(fixed.docked_on(Dock::Center).len() <= 1, "{name}: one center panel at most");
            assert_eq!(fixed, preset, "{name}: a preset needs no repairs");
        }
    }

    #[test]
    fn docking_the_player_to_the_top_and_back() {
        let mut l = Layout::classic();
        l.dock(PanelId::Player, Dock::Top);
        assert_eq!(l.docked_on(Dock::Top), [PanelId::Player]);
        assert!(l.docked_on(Dock::Bottom).is_empty());
        assert_eq!(l.panel(PanelId::Player).size, 96.0, "strip height is kept moving between strips");
    }

    #[test]
    fn moving_between_a_strip_and_a_column_resets_the_size() {
        let mut l = Layout::classic();
        l.dock(PanelId::Player, Dock::Left);
        assert_eq!(l.panel(PanelId::Player).size, 252.0, "a left column gets a column width, not 96");
        l.dock(PanelId::Library, Dock::Bottom);
        assert_eq!(l.panel(PanelId::Library).size, 96.0);
    }

    #[test]
    fn only_one_panel_can_be_the_center() {
        let mut l = Layout::classic();
        l.dock(PanelId::Queue, Dock::Center);
        assert_eq!(l.docked_on(Dock::Center), [PanelId::Queue]);
        assert!(l.panel(PanelId::Songs).floating, "the previous center was let go");
        assert!(l.floating().contains(&PanelId::Songs));
    }

    #[test]
    fn floating_and_docking_a_panel_round_trips() {
        let mut l = Layout::classic();
        l.float(PanelId::Queue, Rect::from_min_size(pos2(100.0, 120.0), vec2(300.0, 400.0)));
        assert!(l.docked_on(Dock::Right).is_empty());
        assert_eq!(l.floating(), [PanelId::Queue]);
        assert_eq!(l.panel(PanelId::Queue).float.rect().min, pos2(100.0, 120.0));

        l.dock(PanelId::Queue, Dock::Right);
        assert_eq!(l.docked_on(Dock::Right), [PanelId::Queue]);
        assert!(l.floating().is_empty());
    }

    #[test]
    fn hidden_panels_still_show_up_in_the_any_lookups() {
        let mut l = Layout::classic();
        l.panel_mut(PanelId::Queue).visible = false;
        assert!(l.docked_on(Dock::Right).is_empty());
        assert_eq!(l.docked_any(Dock::Right), [PanelId::Queue]);
        l.float(PanelId::Library, Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 300.0)));
        l.panel_mut(PanelId::Library).visible = false;
        assert_eq!(l.floating_any(), [PanelId::Video, PanelId::Library], "the hidden video window counts too");
        assert!(l.floating().is_empty());
    }

    #[test]
    fn hidden_panels_are_neither_docked_nor_floating() {
        let mut l = Layout::classic();
        l.panel_mut(PanelId::Queue).visible = false;
        assert!(l.docked_on(Dock::Right).is_empty());
        l.panel_mut(PanelId::Library).floating = true;
        l.panel_mut(PanelId::Library).visible = false;
        assert!(l.floating().is_empty());
    }

    #[test]
    fn panels_on_one_side_keep_their_order_and_the_newest_goes_last() {
        let mut l = Layout::classic();
        l.dock(PanelId::Queue, Dock::Left);
        assert_eq!(l.docked_on(Dock::Left), [PanelId::Library, PanelId::Queue]);
        l.bring_to_front(PanelId::Library);
        assert_eq!(l.docked_on(Dock::Left), [PanelId::Queue, PanelId::Library]);
    }

    #[test]
    fn sanitize_repairs_a_damaged_layout() {
        let mut l = Layout::classic();
        l.panels.remove(&PanelId::Queue);
        l.order = vec![PanelId::Songs, PanelId::Songs, PanelId::Library];
        l.panel_mut(PanelId::Library).size = f32::NAN;
        l.panel_mut(PanelId::Player).size = 100_000.0;
        l.panel_mut(PanelId::Songs).float = Frame4 { x: f32::INFINITY, y: 0.0, w: 10.0, h: 10.0 };
        l.panel_mut(PanelId::Library).dock = Dock::Center; // two centers now

        l.sanitize(SCREEN);

        assert_eq!(l.panels.len(), PanelId::ALL.len());
        let mut order = l.order.clone();
        order.sort();
        assert_eq!(order, PanelId::ALL, "each panel exactly once");
        assert!(l.panel(PanelId::Library).size.is_finite());
        assert_eq!(l.panel(PanelId::Player).size, 480.0);
        assert!(l.panel(PanelId::Songs).float.rect().width() >= MIN_FLOAT.x);
        assert!(l.docked_on(Dock::Center).len() <= 1);
    }

    #[test]
    fn layouts_survive_json_and_unknown_fields() {
        let mut l = Layout::mirrored();
        l.locked = true;
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Layout>(&json).unwrap(), l);
        assert_eq!(serde_json::from_str::<Layout>("{}").unwrap(), Layout::classic());
        assert!(serde_json::from_str::<Layout>(r#"{"locked":true,"future":1}"#).unwrap().locked);
    }

    #[test]
    fn dock_zones_cover_the_edges_and_the_middle() {
        let a = area();
        assert_eq!(dock_zone_at(a, pos2(5.0, 400.0)), Some(Dock::Left));
        assert_eq!(dock_zone_at(a, pos2(1195.0, 400.0)), Some(Dock::Right));
        assert_eq!(dock_zone_at(a, pos2(600.0, 5.0)), Some(Dock::Top));
        assert_eq!(dock_zone_at(a, pos2(600.0, 795.0)), Some(Dock::Bottom));
        assert_eq!(dock_zone_at(a, pos2(600.0, 400.0)), Some(Dock::Center));
        assert_eq!(dock_zone_at(a, pos2(300.0, 300.0)), None, "between the zones");
        assert_eq!(dock_zone_at(a, pos2(-5.0, 400.0)), None, "outside the window");
    }

    #[test]
    fn side_zones_win_over_the_top_and_bottom_in_the_corners() {
        assert_eq!(dock_zone_at(area(), pos2(10.0, 10.0)), Some(Dock::Left));
        assert_eq!(dock_zone_at(area(), pos2(1190.0, 790.0)), Some(Dock::Right));
    }

    #[test]
    fn zone_previews_sit_on_the_matching_edge() {
        let a = area();
        assert_eq!(zone_rect(a, Dock::Left).min, a.min);
        assert_eq!(zone_rect(a, Dock::Right).max, a.max);
        assert_eq!(zone_rect(a, Dock::Top).width(), a.width());
        assert_eq!(zone_rect(a, Dock::Bottom).bottom(), a.bottom());
        assert_eq!(zone_rect(a, Dock::Center).center(), a.center());
        for zone in [Dock::Left, Dock::Right, Dock::Top, Dock::Bottom, Dock::Center] {
            assert!(a.contains_rect(zone_rect(a, zone)), "{zone:?}");
        }
    }

    #[test]
    fn floating_windows_stay_grabbable() {
        let off_left = Rect::from_min_size(pos2(-900.0, 100.0), vec2(300.0, 300.0));
        let r = clamp_float(off_left, SCREEN);
        assert!(r.right() >= KEEP_VISIBLE, "part of the window is still on screen: {r:?}");

        let off_bottom = Rect::from_min_size(pos2(100.0, 5000.0), vec2(300.0, 300.0));
        assert!(clamp_float(off_bottom, SCREEN).top() <= SCREEN.y - TITLE_BAR);

        let above = Rect::from_min_size(pos2(100.0, -50.0), vec2(300.0, 300.0));
        assert_eq!(clamp_float(above, SCREEN).top(), 0.0, "the title bar never leaves the top");
    }

    #[test]
    fn floating_windows_cannot_be_smaller_than_the_minimum_or_bigger_than_the_screen() {
        let tiny = clamp_float(Rect::from_min_size(pos2(10.0, 10.0), vec2(5.0, 5.0)), SCREEN);
        assert_eq!(tiny.size(), MIN_FLOAT);
        let huge = clamp_float(Rect::from_min_size(pos2(0.0, 0.0), vec2(9000.0, 9000.0)), SCREEN);
        assert_eq!(huge.size(), SCREEN);
    }

    #[test]
    fn resizing_moves_only_the_dragged_edges() {
        let r = Rect::from_min_size(pos2(100.0, 100.0), vec2(400.0, 300.0));
        let right = resize(r, Edges::new(false, true, false, false), vec2(50.0, 999.0));
        assert_eq!((right.min, right.width(), right.height()), (r.min, 450.0, 300.0));

        let corner = resize(r, Edges::new(true, false, true, false), vec2(-30.0, -20.0));
        assert_eq!(corner.max, r.max, "the opposite corner is anchored");
        assert_eq!(corner.min, pos2(70.0, 80.0));
    }

    #[test]
    fn resizing_stops_at_the_minimum_size() {
        let r = Rect::from_min_size(pos2(100.0, 100.0), vec2(400.0, 300.0));
        let squeezed = resize(r, Edges::new(false, true, false, true), vec2(-9999.0, -9999.0));
        assert_eq!(squeezed.size(), MIN_FLOAT);
        assert_eq!(squeezed.min, r.min);

        let from_left = resize(r, Edges::new(true, false, false, false), vec2(9999.0, 0.0));
        assert_eq!(from_left.width(), MIN_FLOAT.x);
        assert_eq!(from_left.max.x, r.max.x, "the right edge stays put");
    }

    #[test]
    fn the_video_window_starts_hidden_in_every_preset_and_in_older_layouts() {
        for (name, layout) in Layout::presets() {
            let v = layout.panel(PanelId::Video);
            assert!(!v.visible && v.floating, "{name}");
        }
        let mut old = Layout::classic();
        old.panels.remove(&PanelId::Video);
        old.order.retain(|id| *id != PanelId::Video);
        old.sanitize(vec2(1200.0, 800.0));
        assert!(!old.panel(PanelId::Video).visible);
        assert!(old.order.contains(&PanelId::Video));
    }
}
