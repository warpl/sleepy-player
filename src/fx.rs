//! Short-lived visual effects drawn above the whole UI, such as the burst of
//! hearts when a song is liked.

use std::f32::consts::TAU;
use std::sync::Mutex;

use eframe::egui::{self, Color32, Id, LayerId, Order, Pos2, Vec2, vec2};

use crate::anim;
use crate::widgets::paint_heart;

const LIFETIME: f64 = 0.75;
const PARTICLES: usize = 12;

struct Burst {
    center: Pos2,
    born: f64,
    color: Color32,
    seed: u32,
}

static BURSTS: Mutex<Vec<Burst>> = Mutex::new(Vec::new());

/// Starts a burst of small hearts at `center`. Does nothing with animations off.
pub fn burst(ctx: &egui::Context, center: Pos2, color: Color32) {
    if !anim::motion_enabled() {
        return;
    }
    let born = ctx.input(|i| i.time);
    let seed = (born * 1000.0) as u32 ^ (center.x as u32).wrapping_mul(2_654_435_761);
    BURSTS.lock().unwrap_or_else(|p| p.into_inner()).push(Burst { center, born, color, seed });
    ctx.request_repaint();
}

/// Draws and ages all running effects. Call once per frame, last.
pub fn paint(ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    let mut bursts = BURSTS.lock().unwrap_or_else(|p| p.into_inner());
    bursts.retain(|b| now - b.born < LIFETIME);
    if bursts.is_empty() {
        return;
    }

    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("fx-layer")));
    for burst in bursts.iter() {
        let t = ((now - burst.born) / LIFETIME) as f32;
        for i in 0..PARTICLES {
            let p = particle(burst.seed, i, t);
            let color = burst.color.gamma_multiply(p.alpha);
            paint_heart(&painter, burst.center + p.offset, p.size, true, color);
        }
    }
    ctx.request_repaint();
}

pub struct Particle {
    pub offset: Vec2,
    pub size: f32,
    pub alpha: f32,
}

/// Where particle `i` of a burst is at progress `t` (0 to 1): it flies out
/// along its own angle, slows down, drifts upward and fades.
pub fn particle(seed: u32, i: usize, t: f32) -> Particle {
    let jitter = |salt: u32| -> f32 {
        let mut x = seed.wrapping_add(i as u32 * 7919).wrapping_add(salt).wrapping_mul(2_246_822_519);
        x ^= x >> 15;
        x = x.wrapping_mul(3_266_489_917);
        (x >> 8) as f32 / (1u32 << 24) as f32
    };
    let t = t.clamp(0.0, 1.0);
    let angle = i as f32 / PARTICLES as f32 * TAU + (jitter(1) - 0.5) * 0.5;
    let distance = (26.0 + jitter(2) * 26.0) * anim::ease_out_cubic(t);
    let lift = -14.0 * t * t;
    Particle {
        offset: vec2(angle.cos() * distance, angle.sin() * distance + lift),
        size: (5.0 + jitter(3) * 5.0) * (1.0 - 0.5 * t),
        alpha: (1.0 - t).powf(1.5),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particles_start_at_the_center_fully_visible() {
        for i in 0..PARTICLES {
            let p = particle(42, i, 0.0);
            assert!(p.offset.length() < 0.5, "particle {i} starts at the center");
            assert!((p.alpha - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn particles_fly_outward_and_fade_away() {
        for i in 0..PARTICLES {
            let early = particle(7, i, 0.3);
            let late = particle(7, i, 0.9);
            assert!(late.offset.length() > early.offset.length() * 0.9, "particle {i} keeps moving out");
            assert!(late.alpha < early.alpha);
            assert!(particle(7, i, 1.0).alpha < 1e-6);
        }
    }

    #[test]
    fn particles_spread_in_different_directions() {
        let directions: Vec<Vec2> = (0..PARTICLES).map(|i| particle(1, i, 0.6).offset).collect();
        let mean = directions.iter().fold(Vec2::ZERO, |a, v| a + *v) / PARTICLES as f32;
        assert!(mean.length() < 12.0, "the burst is roughly symmetric, mean {mean:?}");
    }

    #[test]
    fn particles_are_deterministic_per_seed() {
        let a = particle(5, 3, 0.5);
        let b = particle(5, 3, 0.5);
        assert_eq!((a.offset, a.size, a.alpha), (b.offset, b.size, b.alpha));
        assert_ne!(particle(5, 3, 0.5).offset, particle(6, 3, 0.5).offset);
    }
}
