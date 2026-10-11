//! Where panels live on screen: docked panels, floating windows, dragging a
//! panel to a new place, dock-zone previews, and the layout menu.
//!
//! Dragging is driven by the global pointer state rather than by one widget,
//! so a panel can be pulled out of its dock and carried on as a floating
//! window in the same gesture.

use std::collections::BTreeMap;

use eframe::egui::{
    self, Align2, Area, Color32, Context, CornerRadius, CursorIcon, FontId, Frame, Id, LayerId, Margin, Order, Pos2, Rect,
    RichText, Sense, Shadow, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};

use super::App;
use crate::anim;
use crate::layout::{self, Dock, Edges, Layout, NamedLayout, PanelId};
use crate::theme;
use crate::widgets::{self, Icon, icon_button_at, paint_icon};

const HEADER_H: f32 = 32.0;
const PILL_W: f32 = 150.0;
const PILL_H: f32 = 22.0;
const RESIZE_GRIP: f32 = 7.0;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    /// Carrying a panel's window; `grab` is where the pointer holds it.
    Move { panel: PanelId, grab: Vec2 },
    Resize { panel: PanelId, edges: Edges, start: Rect, pointer: Pos2 },
}

#[derive(Clone, Copy, PartialEq)]
enum MenuKind {
    Layout,
    Panel(PanelId),
}

#[derive(Default)]
pub struct DockState {
    drag: Option<Drag>,
    /// The dock zone under the pointer while a panel is being carried.
    zone: Option<Dock>,
    last_zone_rect: Option<Rect>,
    menu: Option<MenuKind>,
    menu_anchor: Option<Rect>,
    menu_epoch: u32,
    save_name: String,
    /// Bumped when the layout is replaced from outside, so egui forgets the
    /// panel sizes it remembered and uses the new ones.
    generation: u32,
    /// Bumped each time a panel starts floating, to replay its opening animation.
    float_epoch: BTreeMap<PanelId, u32>,
    layout_checked: bool,
}

fn panel_margin(id: PanelId) -> Margin {
    match id {
        PanelId::Songs => Margin::symmetric(24, 18),
        PanelId::Player => Margin::symmetric(16, 10),
        PanelId::Library | PanelId::Queue => Margin::same(14),
        PanelId::Video => Margin::same(10),
    }
}

fn cursor_for(edges: Edges) -> CursorIcon {
    match (edges.left || edges.right, edges.top || edges.bottom) {
        (true, true) if edges.left == edges.top => CursorIcon::ResizeNwSe,
        (true, true) => CursorIcon::ResizeNeSw,
        (true, false) => CursorIcon::ResizeHorizontal,
        _ => CursorIcon::ResizeVertical,
    }
}

impl App {
    /// Opens the layout menu under `anchor` (the toolbar button).
    pub(super) fn open_layout_menu(&mut self, anchor: Rect) {
        if self.dock.menu == Some(MenuKind::Layout) {
            self.dock.menu = None;
        } else {
            self.open_menu(MenuKind::Layout, anchor);
        }
    }

    fn open_menu(&mut self, kind: MenuKind, anchor: Rect) {
        self.dock.menu = Some(kind);
        self.dock.menu_anchor = Some(anchor);
        self.dock.menu_epoch += 1;
    }

    /// Replaces the whole layout (a preset, a saved layout, or a reset).
    fn apply_layout(&mut self, ctx: &Context, mut layout: Layout) {
        layout.locked = self.settings.layout.locked;
        layout.sanitize(ctx.content_rect().size());
        for id in layout.floating_any() {
            *self.dock.float_epoch.entry(id).or_default() += 1;
        }
        self.settings.layout = layout;
        self.dock.generation += 1;
    }

    /// Draws every panel where the layout puts it. Called once per frame,
    /// after the top bar, with `ui` being the window.
    pub(super) fn dock_host(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let area = ui.available_rect_before_wrap();
        if !self.dock.layout_checked {
            self.dock.layout_checked = true;
            self.settings.layout.sanitize(ctx.content_rect().size());
        }

        self.drag_step(&ctx, area);
        let layout = self.settings.layout.clone();

        // Strips first so they span the full width, then the columns.
        for side in [Dock::Top, Dock::Bottom, Dock::Left, Dock::Right] {
            for id in layout.docked_any(side) {
                self.docked_panel(ui, &ctx, id, side);
            }
        }
        self.center_panel(ui, &ctx, &layout);
        for id in layout.floating_any() {
            self.floating_window(&ctx, id);
        }
        self.drag_overlay(&ctx, area);
        self.menus(&ctx);
    }

    // ---- docked panels --------------------------------------------------

    fn docked_panel(&mut self, ui: &mut Ui, ctx: &Context, id: PanelId, side: Dock) {
        let state = self.settings.layout.panel(id).clone();
        let shown = anim::fade(ctx, (id, "visible"), state.visible, 0.25);
        if shown < 0.003 {
            return;
        }
        let locked = self.settings.layout.locked;
        let animating = shown < 0.999;

        let panel_id = Id::new(("dock", id, self.dock.generation));
        let panel = match side {
            Dock::Left => egui::Panel::left(panel_id),
            Dock::Right => egui::Panel::right(panel_id),
            Dock::Top => egui::Panel::top(panel_id),
            _ => egui::Panel::bottom(panel_id),
        };
        let frame = Frame::new()
            .fill(theme::panel())
            .stroke(Stroke::new(1.0, theme::stroke()))
            .inner_margin(panel_margin(id));
        let panel = panel.frame(frame);
        let panel = if animating {
            // Sliding in or out: pinned to a size that follows the animation.
            panel.exact_size(state.size * shown).resizable(false)
        } else if side.is_horizontal_strip() {
            panel.default_size(state.size).size_range(56.0..=480.0).resizable(!locked)
        } else {
            panel.default_size(state.size).size_range(160.0..=640.0).resizable(!locked)
        };

        let response = panel
            .show(ui, |ui| {
                ui.set_opacity(shown);
                self.panel_content(ui, id);
            })
            .response;

        if !animating && !locked {
            let measured = if side.is_horizontal_strip() { response.rect.height() } else { response.rect.width() };
            if measured > 40.0 && (measured - state.size).abs() > 0.5 {
                self.settings.layout.panel_mut(id).size = measured;
            }
        }
        self.pill(ctx, id, response.rect);
    }

    fn center_panel(&mut self, ui: &mut Ui, ctx: &Context, layout: &Layout) {
        let center = layout.docked_any(Dock::Center).into_iter().find(|id| layout.panel(*id).visible);
        let frame = Frame::new().fill(theme::bg()).inner_margin(match center {
            Some(id) => panel_margin(id),
            None => Margin::same(24),
        });
        let glow = self.ambient_glow(ctx);
        let response = egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| {
                let (color, alpha) = glow;
                let area = ui.max_rect().expand2(vec2(24.0, 18.0));
                widgets::paint_glow(ui.painter(), area.with_max_y(area.top() + 320.0), color, alpha, true);
                match center {
                    Some(id) => self.panel_content(ui, id),
                    None => self.empty_center(ui, ctx),
                }
            })
            .response;
        if let Some(id) = center {
            self.pill(ctx, id, response.rect);
        }
    }

    /// What the middle shows when no panel is docked there.
    fn empty_center(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.35).max(40.0));
            ui.label(RichText::new("Nothing is docked here").size(20.0).strong());
            ui.label(RichText::new("Drag a panel into the middle of the window, or reset the layout.").color(theme::text_dim()));
            ui.add_space(8.0);
            if ui.button("Reset layout").clicked() {
                self.apply_layout(ctx, Layout::classic());
            }
        });
    }

    // ---- floating windows -------------------------------------------------

    fn floating_window(&mut self, ctx: &Context, id: PanelId) {
        let state = self.settings.layout.panel(id).clone();
        let shown = anim::fade(ctx, (id, "visible"), state.visible, 0.22);
        if shown < 0.003 {
            return;
        }
        let epoch = self.dock.float_epoch.get(&id).copied().unwrap_or(0);
        let opened = anim::appear(ctx, (id, "float-open", epoch), 0.24);
        let locked = self.settings.layout.locked;
        let screen = ctx.content_rect().size();
        let rect = layout::clamp_float(state.float.rect(), screen).translate(vec2(0.0, (1.0 - opened) * 12.0));
        let layer = LayerId::new(Order::Middle, Id::new(("float", id)));

        // Clicking anywhere in a window raises it above the others.
        let pressed_inside = ctx.input(|i| i.pointer.primary_pressed())
            && ctx.pointer_interact_pos().is_some_and(|p| rect.contains(p));
        if pressed_inside && self.settings.layout.floating().last() != Some(&id) {
            self.settings.layout.bring_to_front(id);
            ctx.move_to_top(layer);
        }

        Area::new(Id::new(("float", id)))
            .order(Order::Middle)
            .fixed_pos(rect.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_opacity(shown * opened);
                let (outer, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
                let radius = CornerRadius::same(12);
                let shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(120) };
                ui.painter().add(shadow.as_shape(outer, radius));
                ui.painter().rect_filled(outer, radius, theme::panel());
                ui.painter().rect_stroke(outer, radius, Stroke::new(1.0, theme::stroke()), StrokeKind::Inside);

                let inner = outer.shrink(1.0);
                let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
                child.set_clip_rect(inner);
                self.floating_header(&mut child, id, locked);
                Frame::new().inner_margin(Margin::same(10)).show(&mut child, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.panel_content(ui, id);
                });

                if !locked {
                    self.resize_handles(ui, id, outer, state.float.rect());
                }
            });
    }

    fn floating_header(&mut self, ui: &mut Ui, id: PanelId, locked: bool) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::click_and_drag());
        if !locked {
            let painter = ui.painter();
            paint_icon(painter, pos2(rect.left() + 18.0, rect.center().y), 16.0, Icon::Grip, theme::text_dim());
        }
        let title_x = rect.left() + if locked { 14.0 } else { 34.0 };
        ui.painter().text(
            pos2(title_x, rect.center().y),
            Align2::LEFT_CENTER,
            id.title(),
            FontId::proportional(14.0),
            theme::text(),
        );

        let ctx = ui.ctx().clone();
        let mut menu_anchor = None;
        let mut hide = false;
        if !locked {
            let close = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), Vec2::splat(26.0));
            let menu = Rect::from_center_size(pos2(rect.right() - 46.0, rect.center().y), Vec2::splat(26.0));
            let menu_resp = icon_button_at(ui, menu, Id::new(("float-menu", id)), Icon::Dots, theme::text_dim());
            if menu_resp.on_hover_text("Move or dock").clicked() {
                menu_anchor = Some(menu);
            }
            let close_resp = icon_button_at(ui, close, Id::new(("float-hide", id)), Icon::Close, theme::text_dim());
            hide = close_resp.on_hover_text("Hide").clicked();
        }

        if response.drag_started()
            && !locked
            && let Some(pointer) = ctx.pointer_interact_pos()
        {
            let grab = pointer - self.settings.layout.panel(id).float.rect().min;
            self.dock.drag = Some(Drag::Move { panel: id, grab });
        }
        if response.double_clicked() && !locked {
            self.toggle_float(&ctx, id);
        }
        if let Some(anchor) = menu_anchor {
            self.open_menu(MenuKind::Panel(id), anchor);
        }
        if hide {
            self.settings.layout.panel_mut(id).visible = false;
        }
    }

    fn resize_handles(&mut self, ui: &mut Ui, id: PanelId, outer: Rect, stored: Rect) {
        let g = RESIZE_GRIP;
        let e = Edges::new;
        let handles = [
            (Rect::from_min_max(pos2(outer.right() - g, outer.top() + g), pos2(outer.right() + g, outer.bottom() - g)), e(false, true, false, false)),
            (Rect::from_min_max(pos2(outer.left() - g, outer.top() + g), pos2(outer.left() + g, outer.bottom() - g)), e(true, false, false, false)),
            (Rect::from_min_max(pos2(outer.left() + g, outer.top() - g), pos2(outer.right() - g, outer.top() + g)), e(false, false, true, false)),
            (Rect::from_min_max(pos2(outer.left() + g, outer.bottom() - g), pos2(outer.right() - g, outer.bottom() + g)), e(false, false, false, true)),
            (Rect::from_center_size(outer.right_bottom(), Vec2::splat(g * 2.0)), e(false, true, false, true)),
            (Rect::from_center_size(outer.left_bottom(), Vec2::splat(g * 2.0)), e(true, false, false, true)),
            (Rect::from_center_size(outer.right_top(), Vec2::splat(g * 2.0)), e(false, true, true, false)),
            (Rect::from_center_size(outer.left_top(), Vec2::splat(g * 2.0)), e(true, false, true, false)),
        ];
        for (i, (area, edges)) in handles.into_iter().enumerate() {
            let response = ui.interact(area, Id::new(("float-resize", id, i)), Sense::drag());
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(cursor_for(edges));
            }
            if response.drag_started()
                && let Some(pointer) = ui.ctx().pointer_interact_pos()
            {
                self.dock.drag = Some(Drag::Resize { panel: id, edges, start: stored, pointer });
            }
        }
    }

    // ---- the drag pill on docked panels ---------------------------------

    /// A small handle that fades in at the top of a docked panel when the
    /// pointer is over it: drag it to move the panel, double-click to float
    /// it, or open its menu.
    fn pill(&mut self, ctx: &Context, id: PanelId, panel_rect: Rect) {
        if self.settings.layout.locked {
            return;
        }
        let hovered = self.dock.drag.is_none()
            && ctx.pointer_hover_pos().is_some_and(|p| panel_rect.contains(p) && p.y < panel_rect.top() + 120.0);
        let shown = anim::fade(ctx, (id, "pill"), hovered, 0.15);
        if shown < 0.01 {
            return;
        }

        let rect = Rect::from_center_size(
            pos2(panel_rect.center().x, panel_rect.top() + PILL_H * 0.5 + 5.0),
            vec2(PILL_W, PILL_H),
        );
        let mut start_drag = false;
        let mut toggle = false;
        let mut menu = None;
        Area::new(Id::new(("pill", id))).order(Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            ui.set_opacity(shown);
            let (r, response) = ui.allocate_exact_size(rect.size(), Sense::click_and_drag());
            ui.painter().rect_filled(r, CornerRadius::same(11), theme::surface());
            ui.painter().rect_stroke(r, CornerRadius::same(11), Stroke::new(1.0, theme::stroke()), StrokeKind::Inside);
            paint_icon(ui.painter(), pos2(r.left() + 14.0, r.center().y), 14.0, Icon::Grip, theme::text_dim());
            ui.painter().text(
                pos2(r.left() + 28.0, r.center().y),
                Align2::LEFT_CENTER,
                id.title(),
                FontId::proportional(12.0),
                theme::text_dim(),
            );
            let dots = Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), Vec2::splat(20.0));
            let dots_resp = icon_button_at(ui, dots, Id::new(("pill-menu", id)), Icon::Dots, theme::text_dim());
            if dots_resp.on_hover_text("Move or dock").clicked() {
                menu = Some(dots);
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            start_drag = response.drag_started();
            toggle = response.double_clicked();
        });

        if start_drag && let Some(pointer) = ctx.pointer_interact_pos() {
            self.begin_move(ctx, id, pointer);
        }
        if toggle {
            self.toggle_float(ctx, id);
        }
        if let Some(anchor) = menu {
            self.open_menu(MenuKind::Panel(id), anchor);
        }
    }

    // ---- moving, floating, docking ----------------------------------------

    /// Starts carrying `id`'s window. A docked panel is pulled out of its dock
    /// and appears under the pointer, held near its top-left.
    fn begin_move(&mut self, ctx: &Context, id: PanelId, pointer: Pos2) {
        let state = self.settings.layout.panel(id).clone();
        let grab = if state.floating {
            pointer - state.float.rect().min
        } else {
            let size = state.float.rect().size();
            let grab = vec2(size.x * 0.35, 14.0);
            self.settings.layout.float(id, Rect::from_min_size(pointer - grab, size));
            *self.dock.float_epoch.entry(id).or_default() += 1;
            grab
        };
        self.settings.layout.bring_to_front(id);
        ctx.move_to_top(LayerId::new(Order::Middle, Id::new(("float", id))));
        self.dock.drag = Some(Drag::Move { panel: id, grab });
    }

    /// Floats a docked panel where it is, or docks a floating one where it
    /// last was.
    fn toggle_float(&mut self, ctx: &Context, id: PanelId) {
        let state = self.settings.layout.panel(id).clone();
        if state.floating {
            self.settings.layout.dock(id, state.dock);
            self.dock.generation += 1;
        } else {
            let rect = state.float.rect();
            let screen = ctx.content_rect().size();
            self.settings.layout.float(id, layout::clamp_float(rect, screen));
            *self.dock.float_epoch.entry(id).or_default() += 1;
        }
    }

    /// Follows the pointer for a move or resize in progress, and finishes it
    /// when the button is released.
    fn drag_step(&mut self, ctx: &Context, area: Rect) {
        let Some(drag) = self.dock.drag else {
            self.dock.zone = None;
            return;
        };
        let (pointer, down) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
        let screen = ctx.content_rect().size();

        if let Some(p) = pointer {
            match drag {
                Drag::Move { panel, grab } => {
                    let size = self.settings.layout.panel(panel).float.rect().size();
                    let rect = layout::clamp_float(Rect::from_min_size(p - grab, size), screen);
                    self.settings.layout.panel_mut(panel).float = rect.into();
                    self.dock.zone = layout::dock_zone_at(area, p);
                    ctx.set_cursor_icon(CursorIcon::Grabbing);
                }
                Drag::Resize { panel, edges, start, pointer: origin } => {
                    let rect = layout::clamp_float(layout::resize(start, edges, p - origin), screen);
                    self.settings.layout.panel_mut(panel).float = rect.into();
                    ctx.set_cursor_icon(cursor_for(edges));
                }
            }
        }

        if !down {
            if let Drag::Move { panel, .. } = drag
                && let Some(zone) = self.dock.zone
            {
                self.settings.layout.dock(panel, zone);
                self.dock.generation += 1;
            }
            self.dock.drag = None;
            self.dock.zone = None;
        }
    }

    /// Shows where a carried panel would dock: faint lines along the edges,
    /// and a preview of the hovered zone that glides between zones.
    fn drag_overlay(&mut self, ctx: &Context, area: Rect) {
        let carrying = matches!(self.dock.drag, Some(Drag::Move { .. }));
        let shown = anim::fade(ctx, "zones-visible", carrying, 0.15);
        if shown < 0.01 {
            return;
        }
        let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("dock-zones")));
        let accent = theme::accent();

        let edge = |a: Pos2, b: Pos2| painter.line_segment([a, b], Stroke::new(2.0, accent.gamma_multiply(0.35 * shown)));
        edge(area.left_top(), area.left_bottom());
        edge(area.right_top(), area.right_bottom());
        edge(area.left_top(), area.right_top());
        edge(area.left_bottom(), area.right_bottom());

        if let Some(zone) = self.dock.zone {
            self.dock.last_zone_rect = Some(layout::zone_rect(area, zone));
        }
        let Some(target) = self.dock.last_zone_rect else {
            return;
        };
        let strength = anim::fade(ctx, "zone-active", self.dock.zone.is_some(), 0.15) * shown;
        let glide = |key: &str, value: f32| anim::glide(ctx, ("zone-rect", key), value, 0.14);
        let rect = Rect::from_min_max(
            pos2(glide("l", target.left()), glide("t", target.top())),
            pos2(glide("r", target.right()), glide("b", target.bottom())),
        );
        if strength > 0.01 {
            let radius = CornerRadius::same(12);
            painter.rect_filled(rect, radius, accent.gamma_multiply(0.16 * strength));
            painter.rect_stroke(rect, radius, Stroke::new(2.0, accent.gamma_multiply(0.85 * strength)), StrokeKind::Inside);
            if let Some(zone) = self.dock.zone {
                let label = if zone == Dock::Center { "Dock in the middle".to_owned() } else { format!("Dock {}", zone.label().to_lowercase()) };
                painter.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(16.0), theme::text().gamma_multiply(strength));
            }
        }
    }

    // ---- menus ------------------------------------------------------------

    fn menus(&mut self, ctx: &Context) {
        let (Some(kind), Some(anchor)) = (self.dock.menu, self.dock.menu_anchor) else {
            return;
        };
        let opened = anim::appear(ctx, ("menu-open", self.dock.menu_epoch), 0.14);
        let width = 250.0;
        let screen = ctx.content_rect();
        let x = match kind {
            MenuKind::Layout => (anchor.right() - width).max(8.0),
            MenuKind::Panel(_) => anchor.left().min(screen.right() - width - 8.0).max(8.0),
        };
        let pos = pos2(x, anchor.bottom() + 6.0 - (1.0 - opened) * 6.0);

        let mut close = false;
        let response = Area::new(Id::new("dock-menu")).order(Order::Tooltip).fixed_pos(pos).show(ctx, |ui| {
            ui.set_opacity(opened);
            let shadow = Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(110) };
            Frame::new()
                .fill(theme::surface())
                .stroke(Stroke::new(1.0, theme::stroke()))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(10))
                .shadow(shadow)
                .show(ui, |ui| {
                    ui.set_width(width - 22.0);
                    match kind {
                        MenuKind::Layout => self.layout_menu(ui, ctx, &mut close),
                        MenuKind::Panel(id) => self.panel_menu(ui, ctx, id, &mut close),
                    }
                });
        });

        let menu_rect = response.response.rect;
        let clicked_away = ctx.input(|i| i.pointer.any_pressed())
            && ctx.pointer_interact_pos().is_some_and(|p| !menu_rect.contains(p) && !anchor.contains(p));
        if close || clicked_away || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dock.menu = None;
        }
    }

    fn panel_menu(&mut self, ui: &mut Ui, ctx: &Context, id: PanelId, close: &mut bool) {
        let state = self.settings.layout.panel(id).clone();
        ui.label(RichText::new(id.title()).strong());
        ui.add_space(4.0);
        ui.label(RichText::new("DOCK TO").small().strong().color(theme::text_dim()));
        let sides = [Dock::Left, Dock::Right, Dock::Top, Dock::Bottom, Dock::Center];
        ui.horizontal_wrapped(|ui| {
            for side in sides {
                let current = !state.floating && state.dock == side;
                let button = egui::Button::new(side.label()).selected(current);
                if ui.add_enabled(!current, button).clicked() {
                    self.settings.layout.dock(id, side);
                    self.dock.generation += 1;
                    *close = true;
                }
            }
        });
        ui.add_space(4.0);
        if state.floating {
            if ui.button("Dock back").clicked() {
                self.toggle_float(ctx, id);
                *close = true;
            }
        } else if ui.button("Float as a window").clicked() {
            self.toggle_float(ctx, id);
            *close = true;
        }
        if ui.button("Hide").clicked() {
            self.settings.layout.panel_mut(id).visible = false;
            *close = true;
        }
    }

    fn layout_menu(&mut self, ui: &mut Ui, ctx: &Context, close: &mut bool) {
        ui.label(RichText::new("PANELS").small().strong().color(theme::text_dim()));
        for id in PanelId::ALL {
            let mut visible = self.settings.layout.panel(id).visible;
            if ui.checkbox(&mut visible, id.title()).changed() {
                let p = self.settings.layout.panel_mut(id);
                p.visible = visible;
                if visible && p.floating {
                    *self.dock.float_epoch.entry(id).or_default() += 1;
                }
            }
        }

        ui.add_space(6.0);
        ui.label(RichText::new("LAYOUTS").small().strong().color(theme::text_dim()));
        ui.horizontal_wrapped(|ui| {
            for (name, preset) in Layout::presets() {
                if ui.button(name).clicked() {
                    self.apply_layout(ctx, preset);
                }
            }
        });

        let mut load = None;
        let mut delete = None;
        for (i, saved) in self.settings.saved_layouts.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.button(&saved.name).clicked() {
                    load = Some(i);
                }
                if ui.small_button("Delete").clicked() {
                    delete = Some(i);
                }
            });
        }
        if let Some(i) = load {
            let layout = self.settings.saved_layouts[i].layout.clone();
            self.apply_layout(ctx, layout);
        }
        if let Some(i) = delete {
            self.settings.saved_layouts.remove(i);
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.dock.save_name).hint_text("Name this layout").desired_width(140.0));
            let name = self.dock.save_name.trim().to_owned();
            if ui.add_enabled(!name.is_empty(), egui::Button::new("Save")).clicked() {
                let layout = self.settings.layout.clone();
                match self.settings.saved_layouts.iter_mut().find(|s| s.name == name) {
                    Some(existing) => existing.layout = layout,
                    None => self.settings.saved_layouts.push(NamedLayout { name, layout }),
                }
                self.dock.save_name.clear();
            }
        });

        ui.add_space(6.0);
        ui.separator();
        ui.checkbox(&mut self.settings.layout.locked, "Lock layout")
            .on_hover_text("Hides the drag handles so panels cannot be moved by accident");
        if ui.button("Reset to classic").clicked() {
            self.apply_layout(ctx, Layout::classic());
            *close = true;
        }
    }
}
