//! Decides when to start preparing the next track.

use std::time::Duration;

use crate::models::Track;

/// Fraction of the current track after which the next one is prefetched.
pub const DEFAULT_THRESHOLD: f32 = 0.8;

/// Fires at most once per (current track, next track) pair.
#[derive(Debug)]
pub struct PrefetchTrigger {
    threshold: f32,
    fired_for: Option<(String, String)>,
}

impl PrefetchTrigger {
    /// `threshold` is clamped to `0.0..=1.0`; NaN falls back to the default.
    pub fn new(threshold: f32) -> Self {
        let threshold = if threshold.is_nan() { DEFAULT_THRESHOLD } else { threshold.clamp(0.0, 1.0) };
        Self { threshold, fired_for: None }
    }

    /// Call when a track (re)starts, so the same pair can fire again, e.g.
    /// when a single track repeats.
    pub fn reset(&mut self) {
        self.fired_for = None;
    }

    /// True exactly once, when `position` first reaches the threshold of
    /// `duration` and there is a different `next` track. Without a known
    /// duration nothing can be decided, so it never fires.
    pub fn should_prefetch(
        &mut self,
        current: &Track,
        next: Option<&Track>,
        position: Duration,
        duration: Option<Duration>,
    ) -> bool {
        let Some(next) = next else {
            return false;
        };
        if next.video_id == current.video_id {
            return false; // repeat-one: the file is already loaded
        }
        let Some(duration) = duration.filter(|d| !d.is_zero()) else {
            return false;
        };
        if position.as_secs_f32() < duration.as_secs_f32() * self.threshold {
            return false;
        }

        let key = (current.video_id.clone(), next.video_id.clone());
        if self.fired_for.as_ref() == Some(&key) {
            return false;
        }
        self.fired_for = Some(key);
        true
    }
}

impl Default for PrefetchTrigger {
    fn default() -> Self {
        Self::new(DEFAULT_THRESHOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            video_id: id.into(),
            title: id.into(),
            artist: String::new(),
            duration: None,
            thumbnail_url: None,
            category_id: None,
        }
    }

    const D: Option<Duration> = Some(Duration::from_secs(100));

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn fires_once_at_eighty_percent() {
        let (a, b) = (track("a"), track("b"));
        let mut t = PrefetchTrigger::default();
        assert!(!t.should_prefetch(&a, Some(&b), secs(79), D));
        assert!(t.should_prefetch(&a, Some(&b), secs(80), D));
        assert!(!t.should_prefetch(&a, Some(&b), secs(81), D));
        assert!(!t.should_prefetch(&a, Some(&b), secs(99), D));
    }

    #[test]
    fn fires_again_when_the_next_track_changes() {
        let (a, b, c) = (track("a"), track("b"), track("c"));
        let mut t = PrefetchTrigger::default();
        assert!(t.should_prefetch(&a, Some(&b), secs(90), D));
        // The user queued "c" to play next, so "b" is no longer what follows.
        assert!(t.should_prefetch(&a, Some(&c), secs(90), D));
    }

    #[test]
    fn reset_allows_the_same_pair_to_fire_again() {
        let (a, b) = (track("a"), track("b"));
        let mut t = PrefetchTrigger::default();
        assert!(t.should_prefetch(&a, Some(&b), secs(90), D));
        t.reset();
        assert!(t.should_prefetch(&a, Some(&b), secs(90), D));
    }

    #[test]
    fn never_fires_without_a_next_track_or_a_duration() {
        let (a, b) = (track("a"), track("b"));
        let mut t = PrefetchTrigger::default();
        assert!(!t.should_prefetch(&a, None, secs(99), D));
        assert!(!t.should_prefetch(&a, Some(&b), secs(99), None));
        assert!(!t.should_prefetch(&a, Some(&b), secs(99), Some(Duration::ZERO)));
    }

    #[test]
    fn never_fires_for_a_track_that_is_its_own_successor() {
        let a = track("a");
        let mut t = PrefetchTrigger::default();
        assert!(!t.should_prefetch(&a, Some(&a), secs(99), D));
    }

    #[test]
    fn threshold_is_clamped() {
        let (a, b) = (track("a"), track("b"));
        // A nonsense threshold of 5.0 behaves like 1.0: fires only at the very end.
        let mut t = PrefetchTrigger::new(5.0);
        assert!(!t.should_prefetch(&a, Some(&b), secs(99), D));
        assert!(t.should_prefetch(&a, Some(&b), secs(100), D));
        // NaN falls back to the default.
        let mut t = PrefetchTrigger::new(f32::NAN);
        assert!(t.should_prefetch(&a, Some(&b), secs(80), D));
    }
}
