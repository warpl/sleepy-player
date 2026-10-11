//! User preferences, saved as JSON in the config directory.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::layout::{Layout, NamedLayout};

/// Changes are written this long after the last edit, so dragging a slider
/// or a window does not hit the disk on every frame.
const SAVE_DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Id of the active theme.
    pub theme: String,
    /// Turn off to make every transition instant.
    pub animations: bool,
    /// Tint the background with the color of the current song's cover.
    pub ambient_glow: bool,
    /// Tallest video picture to fetch, in pixels; 0 picks automatically.
    pub video_quality: u32,
    /// Where each panel lives.
    pub layout: Layout,
    /// Layouts the user saved by name.
    pub saved_layouts: Vec<NamedLayout>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "midnight".to_owned(),
            animations: true,
            ambient_glow: true,
            video_quality: 0,
            layout: Layout::classic(),
            saved_layouts: Vec::new(),
        }
    }
}

impl Settings {
    /// `<config dir>/ytmusic/settings.json`
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("settings.json")
    }

    /// Missing or unreadable files give the defaults, so a bad file never
    /// stops the app from starting.
    pub fn load_from(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        // Write beside the target and rename, so a crash cannot leave half a file.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, path)
    }
}

/// Saves settings shortly after they change.
pub struct SettingsStore {
    path: PathBuf,
    saved: Settings,
    changed_at: Option<Instant>,
}

impl SettingsStore {
    pub fn new(path: PathBuf, current: &Settings) -> Self {
        Self { path, saved: current.clone(), changed_at: None }
    }

    /// Call every frame with the live settings.
    pub fn update(&mut self, current: &Settings) {
        self.update_at(Instant::now(), current);
    }

    fn update_at(&mut self, now: Instant, current: &Settings) {
        if *current == self.saved {
            self.changed_at = None;
            return;
        }
        let since = *self.changed_at.get_or_insert(now);
        if now.duration_since(since) >= SAVE_DELAY {
            self.flush(current);
        }
    }

    /// Writes right away if anything changed, e.g. when the app closes.
    pub fn flush(&mut self, current: &Settings) {
        if *current != self.saved && current.save_to(&self.path).is_ok() {
            self.saved = current.clone();
        }
        self.changed_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ytmusic-settings-{}-{name}", std::process::id())).join("settings.json")
    }

    #[test]
    fn round_trips_through_a_file() {
        let path = temp_path("roundtrip");
        let settings = Settings {
            theme: "ocean".into(),
            animations: false,
            ambient_glow: false,
            video_quality: 480,
            layout: Layout::mirrored(),
            saved_layouts: vec![NamedLayout { name: "Mine".into(), layout: Layout::focus() }],
        };
        settings.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), settings);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_and_broken_files_give_defaults() {
        let path = temp_path("broken");
        assert_eq!(Settings::load_from(&path), Settings::default());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn older_files_missing_newer_fields_still_load() {
        let path = temp_path("older");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"theme":"neon","some_future_field":1}"#).unwrap();
        let loaded = Settings::load_from(&path);
        assert_eq!((loaded.theme.as_str(), loaded.animations), ("neon", true));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn saves_only_after_the_delay_and_only_when_changed() {
        let path = temp_path("debounce");
        let mut store = SettingsStore::new(path.clone(), &Settings::default());
        let t0 = Instant::now();

        store.update_at(t0, &Settings::default());
        assert!(!path.exists(), "nothing changed, nothing written");

        let changed = Settings { theme: "neon".into(), ..Settings::default() };
        store.update_at(t0, &changed);
        store.update_at(t0 + Duration::from_millis(200), &changed);
        assert!(!path.exists(), "still inside the delay");

        store.update_at(t0 + Duration::from_millis(600), &changed);
        assert_eq!(Settings::load_from(&path), changed);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn flush_writes_immediately() {
        let path = temp_path("flush");
        let mut store = SettingsStore::new(path.clone(), &Settings::default());
        let changed = Settings { animations: false, ..Settings::default() };
        store.flush(&changed);
        assert_eq!(Settings::load_from(&path), changed);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
