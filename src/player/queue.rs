//! Play queue with repeat modes. Pure data structure: no audio, no I/O.

use crate::models::Track;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    /// Wrap around at the end of the queue.
    All,
    /// Replay the current track when it ends. Skipping still moves on.
    One,
}

#[derive(Debug, Default)]
pub struct Queue {
    tracks: Vec<Track>,
    /// `None` before anything started and after the queue ran out.
    current: Option<usize>,
    repeat: RepeatMode,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the queue. An out-of-range `start` leaves nothing current.
    pub fn set(&mut self, tracks: Vec<Track>, start: usize) {
        self.current = (start < tracks.len()).then_some(start);
        self.tracks = tracks;
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&Track> {
        self.current.and_then(|i| self.tracks.get(i))
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat(&mut self, repeat: RepeatMode) {
        self.repeat = repeat;
    }

    /// The track that will follow the current one when it ends naturally.
    pub fn peek_next(&self) -> Option<&Track> {
        let i = self.current?;
        match self.repeat {
            RepeatMode::One => self.tracks.get(i),
            RepeatMode::All => self.tracks.get((i + 1) % self.tracks.len()),
            RepeatMode::Off => self.tracks.get(i + 1),
        }
    }

    /// Moves on after the current track played to its end.
    pub fn advance(&mut self) -> Option<&Track> {
        let i = self.current?;
        self.current = match self.repeat {
            RepeatMode::One => Some(i),
            RepeatMode::All => Some((i + 1) % self.tracks.len()),
            RepeatMode::Off => (i + 1 < self.tracks.len()).then_some(i + 1),
        };
        self.current()
    }

    /// The user asked for the next track: repeat-one does not apply.
    pub fn skip_next(&mut self) -> Option<&Track> {
        let i = self.current?;
        self.current = match self.repeat {
            RepeatMode::Off => (i + 1 < self.tracks.len()).then_some(i + 1),
            RepeatMode::All | RepeatMode::One => Some((i + 1) % self.tracks.len()),
        };
        self.current()
    }

    /// The user asked for the previous track. At the first track this stays
    /// put (or wraps with repeat-all).
    pub fn skip_previous(&mut self) -> Option<&Track> {
        let i = self.current?;
        self.current = Some(match (i, self.repeat) {
            (0, RepeatMode::All) => self.tracks.len() - 1,
            (0, _) => 0,
            (i, _) => i - 1,
        });
        self.current()
    }

    pub fn enqueue(&mut self, track: Track) {
        self.tracks.push(track);
    }

    /// Inserts right after the current track (or at the end if none is current).
    pub fn play_next(&mut self, track: Track) {
        let at = self.current.map_or(self.tracks.len(), |i| i + 1);
        self.tracks.insert(at, track);
    }

    /// Removes the track at `index`. The playing track cannot be removed.
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.tracks.len() || Some(index) == self.current {
            return false;
        }
        self.tracks.remove(index);
        if let Some(current) = self.current.as_mut()
            && index < *current
        {
            *current -= 1;
        }
        true
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
        self.current = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn track(id: &str) -> Track {
        Track {
            video_id: id.into(),
            title: id.to_uppercase(),
            artist: "artist".into(),
            duration: None,
            thumbnail_url: None,
            category_id: None,
        }
    }

    fn queue(ids: &[&str], start: usize) -> Queue {
        let mut q = Queue::new();
        q.set(ids.iter().map(|id| track(id)).collect(), start);
        q
    }

    fn id(t: Option<&Track>) -> Option<&str> {
        t.map(|t| t.video_id.as_str())
    }

    #[test]
    fn plays_through_and_runs_out() {
        let mut q = queue(&["a", "b"], 0);
        assert_eq!(id(q.current()), Some("a"));
        assert_eq!(id(q.peek_next()), Some("b"));
        assert_eq!(id(q.advance()), Some("b"));
        assert_eq!(id(q.peek_next()), None);
        assert_eq!(id(q.advance()), None);
        assert_eq!(q.current_index(), None);
    }

    #[test]
    fn repeat_all_wraps_in_both_directions() {
        let mut q = queue(&["a", "b"], 1);
        q.set_repeat(RepeatMode::All);
        assert_eq!(id(q.peek_next()), Some("a"));
        assert_eq!(id(q.advance()), Some("a"));
        assert_eq!(id(q.skip_previous()), Some("b"));
    }

    #[test]
    fn repeat_one_replays_on_end_but_skip_moves_on() {
        let mut q = queue(&["a", "b"], 0);
        q.set_repeat(RepeatMode::One);
        assert_eq!(id(q.peek_next()), Some("a"));
        assert_eq!(id(q.advance()), Some("a"));
        assert_eq!(id(q.skip_next()), Some("b"));
    }

    #[test]
    fn skipping_past_the_end_stops_without_repeat() {
        let mut q = queue(&["a"], 0);
        assert_eq!(id(q.skip_next()), None);
    }

    #[test]
    fn previous_at_the_start_restarts_the_first_track() {
        let mut q = queue(&["a", "b"], 0);
        assert_eq!(id(q.skip_previous()), Some("a"));
    }

    #[test]
    fn play_next_inserts_after_current_and_enqueue_appends() {
        let mut q = queue(&["a", "b"], 0);
        q.play_next(track("x"));
        q.enqueue(track("z"));
        let ids: Vec<_> = q.tracks().iter().map(|t| t.video_id.as_str()).collect();
        assert_eq!(ids, ["a", "x", "b", "z"]);
        assert_eq!(id(q.peek_next()), Some("x"));
    }

    #[test]
    fn remove_keeps_the_current_track_pointing_at_the_same_song() {
        let mut q = queue(&["a", "b", "c"], 2);
        assert!(q.remove(0));
        assert_eq!(id(q.current()), Some("c"));
        assert!(!q.remove(1), "the playing track cannot be removed");
        assert!(!q.remove(9));
        assert!(q.remove(0));
        assert_eq!(id(q.current()), Some("c"));
    }

    #[test]
    fn out_of_range_start_selects_nothing() {
        let q = queue(&["a"], 5);
        assert!(q.current().is_none());
        assert!(q.peek_next().is_none());
    }

    #[test]
    fn empty_queue_is_safe() {
        let mut q = Queue::new();
        q.set_repeat(RepeatMode::All);
        assert!(q.peek_next().is_none());
        assert!(q.advance().is_none());
        assert!(q.skip_next().is_none());
        assert!(q.skip_previous().is_none());
    }
}
