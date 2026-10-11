//! Small notifications that slide in at the top right and fade out.

use eframe::egui::{self, Align2, CornerRadius, Frame, Id, Margin, Order, RichText, Sense, Stroke, vec2};

use crate::anim;
use crate::theme;

const ENTER: f32 = 0.28;
const EXIT: f32 = 0.35;
/// Distance from the top of the window, so toasts clear the top bar.
const TOP_OFFSET: f32 = 74.0;
const MAX_VISIBLE: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

impl ToastKind {
    /// How long the toast stays, errors longer so they can be read.
    fn lifetime(self) -> f32 {
        match self {
            Self::Error => 6.0,
            _ => 3.2,
        }
    }
}

struct Toast {
    id: u64,
    kind: ToastKind,
    text: String,
    born: f64,
    /// Set when the user clicks it away; it then fades out immediately.
    dismissed_at: Option<f64>,
}

#[derive(Default)]
pub struct Toasts {
    items: Vec<Toast>,
    next_id: u64,
}

/// 0 to 1 opacity of a toast `age` seconds old that lives `life` seconds.
pub fn opacity(age: f32, life: f32) -> f32 {
    if age < 0.0 {
        return 0.0;
    }
    let fade_in = (age / ENTER).clamp(0.0, 1.0);
    let fade_out = ((life + EXIT - age) / EXIT).clamp(0.0, 1.0);
    anim::ease_out_cubic(fade_in).min(fade_out)
}

impl Toasts {
    /// Shows a message. The same text already on screen is refreshed instead
    /// of stacking up.
    pub fn push(&mut self, ctx: &egui::Context, kind: ToastKind, text: impl Into<String>) {
        let text = text.into();
        let now = ctx.input(|i| i.time);
        if let Some(existing) = self.items.iter_mut().find(|t| t.text == text && t.dismissed_at.is_none()) {
            existing.born = now;
            existing.kind = kind;
            return;
        }
        self.next_id += 1;
        self.items.push(Toast { id: self.next_id, kind, text, born: now, dismissed_at: None });
        ctx.request_repaint();
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.items.retain(|t| {
            let life = t.kind.lifetime();
            match t.dismissed_at {
                Some(at) => ((now - at) as f32) < EXIT,
                None => ((now - t.born) as f32) < life + EXIT,
            }
        });
        // Only the newest few are drawn; older ones age out unseen.
        let start = self.items.len().saturating_sub(MAX_VISIBLE);

        let screen = ctx.content_rect();
        let mut y = TOP_OFFSET;
        let mut dismiss = None;
        for toast in &self.items[start..] {
            let (alpha, slide) = match toast.dismissed_at {
                Some(at) => {
                    let a = 1.0 - ((now - at) as f32 / EXIT).clamp(0.0, 1.0);
                    (a, 0.0)
                }
                None => {
                    let age = (now - toast.born) as f32;
                    (opacity(age, toast.kind.lifetime()), (1.0 - anim::ease_out_cubic(age / ENTER)) * 22.0)
                }
            };
            let alpha = if anim::motion_enabled() { alpha } else { alpha.round() };

            let accent = match toast.kind {
                ToastKind::Info => theme::accent(),
                ToastKind::Success => theme::success(),
                ToastKind::Error => theme::danger(),
            };
            let response = egui::Area::new(Id::new(("toast", toast.id)))
                .order(Order::Tooltip)
                .anchor(Align2::RIGHT_TOP, vec2(-16.0 + slide, y))
                .sense(Sense::click())
                .show(ctx, |ui| {
                    ui.set_opacity(alpha);
                    Frame::new()
                        .fill(theme::surface())
                        .stroke(Stroke::new(1.0, theme::stroke()))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width((screen.width() * 0.4).clamp(220.0, 380.0));
                            ui.horizontal(|ui| {
                                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 4.0, accent);
                                ui.label(RichText::new(&toast.text).color(theme::text()));
                            });
                        });
                })
                .response;
            if response.clicked() {
                dismiss = Some(toast.id);
            }
            y += response.rect.height() + 8.0;
        }

        if let Some(id) = dismiss
            && let Some(toast) = self.items.iter_mut().find(|t| t.id == id)
        {
            toast.dismissed_at = Some(now);
        }
        if !self.items.is_empty() {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_fade_in_hold_and_fade_out() {
        let life = 3.2;
        assert_eq!(opacity(0.0, life), 0.0);
        assert!(opacity(0.1, life) > 0.0 && opacity(0.1, life) < 1.0);
        assert_eq!(opacity(1.0, life), 1.0);
        assert!(opacity(life + 0.1, life) < 1.0);
        assert_eq!(opacity(life + EXIT, life), 0.0);
        assert_eq!(opacity(-1.0, life), 0.0);
    }

    #[test]
    fn errors_stay_longer_than_other_toasts() {
        assert!(ToastKind::Error.lifetime() > ToastKind::Info.lifetime());
        assert_eq!(ToastKind::Info.lifetime(), ToastKind::Success.lifetime());
    }

    #[test]
    fn opacity_never_leaves_the_unit_range() {
        for i in -10..100 {
            let o = opacity(i as f32 * 0.1, 3.2);
            assert!((0.0..=1.0).contains(&o), "age {i}: {o}");
        }
    }
}
