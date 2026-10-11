//! Motion helpers: easing curves, a global reduce-motion switch, and small
//! per-widget animations built on egui's animation manager.
//!
//! Every duration goes through [`secs`], so turning animations off makes all
//! transitions instant without touching the call sites.

use std::fmt::Debug;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{self, Id};

static MOTION: AtomicBool = AtomicBool::new(true);

pub fn motion_enabled() -> bool {
    MOTION.load(Ordering::Relaxed)
}

pub fn set_motion(enabled: bool) {
    MOTION.store(enabled, Ordering::Relaxed);
}

/// `seconds`, or zero when animations are turned off.
pub fn secs(seconds: f32) -> f32 {
    if motion_enabled() { seconds } else { 0.0 }
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

/// Overshoots slightly before settling at 1: good for "pop" effects.
pub fn ease_out_back(t: f32) -> f32 {
    const C1: f32 = 1.701_58;
    const C3: f32 = C1 + 1.0;
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + C3 * t.powi(3) + C1 * t.powi(2)
}

/// Follows `on` smoothly: 0 when false, 1 when true, easing in between.
pub fn fade(ctx: &egui::Context, id: impl Hash + Debug, on: bool, seconds: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(Id::new(id), on, secs(seconds), egui::emath::easing::cubic_out)
}

/// Like [`fade`] but linear, for effects that apply their own easing.
pub fn progress(ctx: &egui::Context, id: impl Hash + Debug, on: bool, seconds: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(Id::new(id), on, secs(seconds), egui::emath::easing::linear)
}

/// 0 to 1 over `seconds` starting the first time `id` is drawn: for things
/// that should fade or slide in when they first appear.
pub fn appear(ctx: &egui::Context, id: impl Hash + Debug, seconds: f32) -> f32 {
    if !motion_enabled() {
        return 1.0;
    }
    let now = ctx.input(|i| i.time);
    let id = Id::new(id);
    let born = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with::<f64>(id, || now));
    let t = ((now - born) as f32 / seconds.max(0.001)).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    ease_out_cubic(t)
}

/// Moves toward `target` over `seconds`, easing out.
pub fn glide(ctx: &egui::Context, id: impl Hash + Debug, target: f32, seconds: f32) -> f32 {
    ctx.animate_value_with_time(Id::new(id), target, secs(seconds))
}

/// Linear interpolation.
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easings_start_at_zero_and_end_at_one() {
        for ease in [ease_out_cubic, ease_in_out_cubic, ease_out_back] {
            assert!(ease(0.0).abs() < 1e-5);
            assert!((ease(1.0) - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn easings_are_clamped_outside_the_unit_range() {
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(2.0), 1.0);
        assert!((ease_in_out_cubic(5.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn ease_out_back_overshoots() {
        let peak = (1..100).map(|i| ease_out_back(i as f32 / 100.0)).fold(0.0_f32, f32::max);
        assert!(peak > 1.0 && peak < 1.2, "peak {peak}");
    }

    #[test]
    fn mix_interpolates() {
        assert_eq!(mix(10.0, 20.0, 0.0), 10.0);
        assert_eq!(mix(10.0, 20.0, 0.5), 15.0);
        assert_eq!(mix(10.0, 20.0, 1.0), 20.0);
    }

    // Both switch positions are checked in one test: the flag is global, so
    // separate tests would race each other.
    #[test]
    fn turning_motion_off_zeroes_every_duration() {
        set_motion(true);
        assert_eq!(secs(0.3), 0.3);
        set_motion(false);
        assert_eq!(secs(0.3), 0.0);
        set_motion(true);
    }
}
