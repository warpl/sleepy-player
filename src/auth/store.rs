//! Where tokens live between runs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::AuthError;
use super::oauth::TokenSet;

/// Synchronous on purpose: OS credential stores are blocking APIs.
/// [`super::TokenManager`] calls them from `spawn_blocking`.
pub trait TokenStore: Send + Sync {
    fn load(&self) -> Result<Option<TokenSet>, AuthError>;
    fn save(&self, tokens: &TokenSet) -> Result<(), AuthError>;
    fn clear(&self) -> Result<(), AuthError>;
}

fn storage_err(e: impl std::fmt::Display) -> AuthError {
    AuthError::Storage(e.to_string())
}

/// In-memory only. Useful for tests and "don't remember me" sessions.
#[derive(Debug, Default)]
pub struct MemoryStore(Mutex<Option<TokenSet>>);

impl TokenStore for MemoryStore {
    fn load(&self) -> Result<Option<TokenSet>, AuthError> {
        Ok(self.0.lock().expect("store lock").clone())
    }

    fn save(&self, tokens: &TokenSet) -> Result<(), AuthError> {
        *self.0.lock().expect("store lock") = Some(tokens.clone());
        Ok(())
    }

    fn clear(&self) -> Result<(), AuthError> {
        *self.0.lock().expect("store lock") = None;
        Ok(())
    }
}

/// JSON file readable only by the current user (mode 0600 on Unix).
///
/// The contents are **not encrypted**; they are protected by file
/// permissions, the same trade-off made by `gcloud` and `gh`. On Windows the
/// file inherits the ACL of the user's profile directory.
#[derive(Debug)]
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// `<config dir>/ytmusic/token.json`
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("token.json")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl TokenStore for FileStore {
    fn load(&self) -> Result<Option<TokenSet>, AuthError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(storage_err),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(storage_err(e)),
        }
    }

    fn save(&self, tokens: &TokenSet) -> Result<(), AuthError> {
        use std::io::Write;

        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(storage_err)?;
        }
        let json = serde_json::to_vec(tokens).map_err(storage_err)?;

        // Write a private temp file, then rename, so a crash never leaves a
        // truncated or world-readable token file.
        let tmp = self.path.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(storage_err)?;
        file.write_all(&json).map_err(storage_err)?;
        file.sync_all().map_err(storage_err)?;
        drop(file);
        std::fs::rename(&tmp, &self.path).map_err(storage_err)
    }

    fn clear(&self) -> Result<(), AuthError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(storage_err(e)),
        }
    }
}

/// OS credential store: Secret Service (GNOME Keyring, KWallet) on Linux,
/// Credential Manager on Windows.
#[cfg(feature = "keyring")]
#[derive(Debug)]
pub struct KeyringStore {
    service: String,
    account: String,
}

#[cfg(feature = "keyring")]
impl KeyringStore {
    pub fn new(service: impl Into<String>, account: impl Into<String>) -> Self {
        Self { service: service.into(), account: account.into() }
    }

    fn entry(&self) -> Result<keyring::Entry, AuthError> {
        keyring::Entry::new(&self.service, &self.account).map_err(storage_err)
    }
}

#[cfg(feature = "keyring")]
impl TokenStore for KeyringStore {
    fn load(&self) -> Result<Option<TokenSet>, AuthError> {
        match self.entry()?.get_password() {
            Ok(json) => serde_json::from_str(&json).map(Some).map_err(storage_err),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(storage_err(e)),
        }
    }

    fn save(&self, tokens: &TokenSet) -> Result<(), AuthError> {
        let json = serde_json::to_string(tokens).map_err(storage_err)?;
        self.entry()?.set_password(&json).map_err(storage_err)
    }

    fn clear(&self) -> Result<(), AuthError> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(storage_err(e)),
        }
    }
}

/// Prefers `primary` and falls back to `secondary` when the primary store is
/// unavailable, e.g. a headless Linux box with no Secret Service daemon.
pub struct FallbackStore {
    primary: Box<dyn TokenStore>,
    secondary: Box<dyn TokenStore>,
}

impl FallbackStore {
    pub fn new(primary: Box<dyn TokenStore>, secondary: Box<dyn TokenStore>) -> Self {
        Self { primary, secondary }
    }
}

impl TokenStore for FallbackStore {
    fn load(&self) -> Result<Option<TokenSet>, AuthError> {
        match self.primary.load() {
            Ok(Some(tokens)) => Ok(Some(tokens)),
            Ok(None) | Err(_) => self.secondary.load(),
        }
    }

    fn save(&self, tokens: &TokenSet) -> Result<(), AuthError> {
        match self.primary.save(tokens) {
            Ok(()) => {
                // Don't leave a stale copy behind in the weaker store.
                let _ = self.secondary.clear();
                Ok(())
            }
            Err(_) => self.secondary.save(tokens),
        }
    }

    fn clear(&self) -> Result<(), AuthError> {
        let first = self.primary.clear();
        let second = self.secondary.clear();
        first.and(second)
    }
}

/// OS keyring when built with the `keyring` feature, falling back to a
/// private file; otherwise just the file.
pub fn default_store() -> Arc<dyn TokenStore> {
    store_for("google-oauth", "token.json")
}

/// A store for another service's tokens: the keyring entry `account` of the
/// app's service, falling back to `<config dir>/ytmusic/<file_name>`.
pub fn store_for(account: &str, file_name: &str) -> Arc<dyn TokenStore> {
    let dir = FileStore::default_path().parent().map(Path::to_path_buf).unwrap_or_default();
    let file = Box::new(FileStore::new(dir.join(file_name)));
    #[cfg(feature = "keyring")]
    {
        let keyring = Box::new(KeyringStore::new("ytmusic", account));
        Arc::new(FallbackStore::new(keyring, file))
    }
    #[cfg(not(feature = "keyring"))]
    {
        let _ = account;
        Arc::new(*file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> TokenSet {
        TokenSet {
            access_token: "a".into(),
            refresh_token: Some("r".into()),
            expires_at: 42,
            scope: Some("s".into()),
        }
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ytmusic-test-{}-{name}", std::process::id())).join("token.json")
    }

    #[test]
    fn file_store_round_trips_and_clears() {
        let path = temp_path("roundtrip");
        let store = FileStore::new(&path);
        assert_eq!(store.load().unwrap(), None);

        store.save(&sample()).unwrap();
        assert_eq!(store.load().unwrap(), Some(sample()));

        store.clear().unwrap();
        assert_eq!(store.load().unwrap(), None);
        store.clear().unwrap(); // clearing twice is fine
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn file_store_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("perms");
        let store = FileStore::new(&path);
        store.save(&sample()).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_file_is_an_error_not_a_panic() {
        let path = temp_path("corrupt");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{not json").unwrap();
        assert!(matches!(FileStore::new(&path).load(), Err(AuthError::Storage(_))));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    struct Broken;
    impl TokenStore for Broken {
        fn load(&self) -> Result<Option<TokenSet>, AuthError> {
            Err(AuthError::Storage("no secret service".into()))
        }
        fn save(&self, _: &TokenSet) -> Result<(), AuthError> {
            Err(AuthError::Storage("no secret service".into()))
        }
        fn clear(&self) -> Result<(), AuthError> {
            Err(AuthError::Storage("no secret service".into()))
        }
    }

    #[test]
    fn fallback_uses_secondary_when_primary_is_unavailable() {
        let store = FallbackStore::new(Box::new(Broken), Box::new(MemoryStore::default()));
        store.save(&sample()).unwrap();
        assert_eq!(store.load().unwrap(), Some(sample()));
    }

    #[test]
    fn fallback_prefers_primary_and_drops_the_stale_secondary_copy() {
        let primary = Arc::new(MemoryStore::default());
        let secondary = Arc::new(MemoryStore::default());
        secondary.save(&sample()).unwrap();

        struct Shared(Arc<MemoryStore>);
        impl TokenStore for Shared {
            fn load(&self) -> Result<Option<TokenSet>, AuthError> {
                self.0.load()
            }
            fn save(&self, t: &TokenSet) -> Result<(), AuthError> {
                self.0.save(t)
            }
            fn clear(&self) -> Result<(), AuthError> {
                self.0.clear()
            }
        }

        let store = FallbackStore::new(Box::new(Shared(primary.clone())), Box::new(Shared(secondary.clone())));
        store.save(&sample()).unwrap();
        assert_eq!(primary.load().unwrap(), Some(sample()));
        assert_eq!(secondary.load().unwrap(), None);
    }
}
