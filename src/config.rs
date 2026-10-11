//! Google OAuth client credentials: environment first, then a config file.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const CLIENT_ID_SUFFIX: &str = ".apps.googleusercontent.com";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleConfig {
    pub client_id: String,
    /// Google issues a secret for desktop clients and its token endpoint
    /// expects it, although it cannot be kept confidential in a desktop app.
    #[serde(default)]
    pub client_secret: Option<String>,
}

impl fmt::Debug for GoogleConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GoogleConfig")
            .field("client_id", &self.client_id)
            .field("client_secret", &self.client_secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl GoogleConfig {
    /// Trims the inputs and drops an empty secret.
    pub fn new(client_id: &str, client_secret: &str) -> Self {
        let secret = client_secret.trim();
        Self {
            client_id: client_id.trim().to_owned(),
            client_secret: (!secret.is_empty()).then(|| secret.to_owned()),
        }
    }

    /// True when the ID looks like a Google OAuth client ID. Catches the
    /// common mistake of pasting something else, before a browser round trip.
    pub fn is_plausible(&self) -> bool {
        self.client_id.len() > CLIENT_ID_SUFFIX.len() && self.client_id.ends_with(CLIENT_ID_SUFFIX)
    }

    /// `<config dir>/ytmusic/config.json`
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("config.json")
    }

    /// `YTMUSIC_CLIENT_ID` / `YTMUSIC_CLIENT_SECRET` if set, otherwise the file.
    pub fn load() -> Option<Self> {
        Self::from_env().or_else(|| Self::load_from(&Self::default_path()))
    }

    fn from_env() -> Option<Self> {
        let id = std::env::var("YTMUSIC_CLIENT_ID").ok()?;
        let secret = std::env::var("YTMUSIC_CLIENT_SECRET").unwrap_or_default();
        let config = Self::new(&id, &secret);
        (!config.client_id.is_empty()).then_some(config)
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let config: Self = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        (!config.client_id.is_empty()).then_some(config)
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write;

        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        options.open(path)?.write_all(&json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ytmusic-config-{}-{name}", std::process::id())).join("config.json")
    }

    #[test]
    fn inputs_are_trimmed_and_empty_secret_is_dropped() {
        let c = GoogleConfig::new("  abc.apps.googleusercontent.com \n", "   ");
        assert_eq!(c.client_id, "abc.apps.googleusercontent.com");
        assert_eq!(c.client_secret, None);
        assert_eq!(GoogleConfig::new("a", " s ").client_secret.as_deref(), Some("s"));
    }

    #[test]
    fn plausibility_check_matches_google_client_ids() {
        assert!(GoogleConfig::new("1234-abc.apps.googleusercontent.com", "").is_plausible());
        assert!(!GoogleConfig::new("", "").is_plausible());
        assert!(!GoogleConfig::new("GOCSPX-secret", "").is_plausible());
        assert!(!GoogleConfig::new(".apps.googleusercontent.com", "").is_plausible());
    }

    #[test]
    fn round_trips_through_a_file() {
        let path = temp_file("roundtrip");
        let config = GoogleConfig::new("id.apps.googleusercontent.com", "secret");
        config.save_to(&path).unwrap();
        assert_eq!(GoogleConfig::load_from(&path), Some(config));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_or_broken_files_load_as_none() {
        let path = temp_file("broken");
        assert_eq!(GoogleConfig::load_from(&path), None);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{nope").unwrap();
        assert_eq!(GoogleConfig::load_from(&path), None);
        std::fs::write(&path, r#"{"client_id":""}"#).unwrap();
        assert_eq!(GoogleConfig::load_from(&path), None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn debug_output_hides_the_secret() {
        let shown = format!("{:?}", GoogleConfig::new("id", "very-secret"));
        assert!(!shown.contains("very-secret"));
    }
}
