//! API keys and sign-in tokens of remote AI providers.
//!
//! * Secrets live in the desktop keyring (Secret Service: GNOME Keyring, KWallet…)
//!   through the [`keyring`] crate. Inside the snap this needs the
//!   `password-manager-service` interface (`snap connect scrivano:password-manager-service`).
//! * When the keyring cannot be used, they go to `credentials.json` in the config folder
//!   with permissions `0600` (only this user can read it). It is **not** encrypted, and
//!   the interface says so.
//! * `settings.toml` only keeps a reference (the account name), never the secret.
//! * Nothing here prints a secret: [`Secret`] and the stores redact themselves in
//!   `Debug`.
//!
//! The keyring is reached over D-Bus and may show an unlock prompt, so the UI calls
//! [`Credentials`] (which works on background threads and keeps a cache) instead of
//! the stores directly.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};

/// Service name of every keyring entry.
pub const KEYRING_SERVICE: &str = "scrivano";

/// Account of the key of the local OpenAI-compatible server.
pub const ACCOUNT_LOCAL_SERVER: &str = "openai-local";
/// Account of the OpenRouter key.
pub const ACCOUNT_OPENROUTER: &str = "openrouter";
/// Account of the "Sign in with ChatGPT" session (JSON token set).
pub const ACCOUNT_CHATGPT: &str = "chatgpt";

/// Account of the key of a remote OpenAI-compatible server. Bound to the host, so a
/// key is never sent to another server after the address changes.
pub fn remote_account(host: &str) -> String {
    format!("remote:{}", host.trim().to_ascii_lowercase())
}

/// Where secrets are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreLocation {
    /// The desktop keyring (Secret Service).
    Keyring,
    /// A file only this user can read (`0600`), not encrypted.
    File(PathBuf),
    /// Memory only (tests).
    Memory,
    /// Not checked yet (nothing has been read or saved in this session).
    Unknown,
}

impl StoreLocation {
    /// One sentence for the interface.
    pub fn describe(&self) -> String {
        match self {
            StoreLocation::Keyring => tr!(
                es: "Guardada en el llavero del sistema.",
                en: "Stored in the system keyring."
            )
            .to_string(),
            StoreLocation::File(path) => {
                let path = path.display().to_string();
                trf!(
                    es: "Guardada en un archivo que solo tú puedes leer ({path}), sin cifrar: \
                     el llavero del sistema no está disponible.",
                    en: "Stored in a file only you can read ({path}), not encrypted: the system \
                     keyring is not available."
                )
            }
            StoreLocation::Memory => {
                tr!(es: "Guardada solo en memoria.", en: "Kept in memory only.").to_string()
            }
            StoreLocation::Unknown => tr!(
                es: "Se guarda en el llavero del sistema (o, si no está disponible, en un \
                 archivo que solo tú puedes leer).",
                en: "Stored in the system keyring (or, if it is not available, in a file only \
                 you can read)."
            )
            .to_string(),
        }
    }
}

/// A failed credential operation. `Display` is shown to the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialError {
    /// Neither the keyring nor the file could be used.
    Unavailable,
}

impl std::fmt::Display for CredentialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr!(
            es: "No se pudo guardar ni leer la clave en este equipo (ni en el llavero ni en un \
             archivo protegido).",
            en: "The key could not be stored or read on this computer (neither in the keyring \
             nor in a protected file)."
        ))
    }
}

impl std::error::Error for CredentialError {}

/// A secret value. Its `Debug` never shows the content.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() {
            "Secret(<empty>)"
        } else {
            "Secret(<redacted>)"
        })
    }
}

/// Somewhere secrets can be kept. Implementations may block (D-Bus, disk).
pub trait SecretStore: Send + Sync {
    /// `Ok(None)` when nothing is stored for `account`.
    ///
    /// # Errors
    /// The store cannot be used.
    fn get(&self, account: &str) -> Result<Option<String>, CredentialError>;
    /// # Errors
    /// The store cannot be used.
    fn set(&self, account: &str, secret: &str) -> Result<(), CredentialError>;
    /// Deleting something that does not exist is not an error.
    ///
    /// # Errors
    /// The store cannot be used.
    fn delete(&self, account: &str) -> Result<(), CredentialError>;
    fn location(&self) -> StoreLocation;
}

// ── In memory (tests) ────────────────────────────────────────────────────────

/// Keeps secrets in memory. For tests and as a last resort.
#[derive(Default)]
pub struct MemoryStore {
    entries: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemoryStore {
    fn get(&self, account: &str) -> Result<Option<String>, CredentialError> {
        let entries = self
            .entries
            .lock()
            .map_err(|_| CredentialError::Unavailable)?;
        Ok(entries.get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), CredentialError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| CredentialError::Unavailable)?;
        entries.insert(account.to_string(), secret.to_string());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), CredentialError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| CredentialError::Unavailable)?;
        entries.remove(account);
        Ok(())
    }

    fn location(&self) -> StoreLocation {
        StoreLocation::Memory
    }
}

// ── File with 0600 permissions ───────────────────────────────────────────────

/// `credentials.json` readable only by this user. Not encrypted.
pub struct FileStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    /// `credentials.json` next to `settings.toml`.
    pub fn in_config_dir() -> Self {
        Self::new(crate::audio_devices::AppSettings::config_dir().join("credentials.json"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_all(&self) -> Result<BTreeMap<String, String>, CredentialError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                restrict_permissions(&self.path);
                serde_json::from_slice(&bytes).map_err(|_| CredentialError::Unavailable)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(_) => Err(CredentialError::Unavailable),
        }
    }

    fn write_all(&self, entries: &BTreeMap<String, String>) -> Result<(), CredentialError> {
        if entries.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(_) => Err(CredentialError::Unavailable),
            };
        }
        let bytes = serde_json::to_vec_pretty(entries).map_err(|_| CredentialError::Unavailable)?;
        write_private(&self.path, &bytes).map_err(|_| CredentialError::Unavailable)
    }
}

/// Writes `bytes` atomically to a file created with mode `0600`.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".credentials.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Makes sure an existing file is `0600` (someone may have copied it around).
fn restrict_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.permissions().mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

impl SecretStore for FileStore {
    fn get(&self, account: &str) -> Result<Option<String>, CredentialError> {
        let _guard = self.lock.lock().map_err(|_| CredentialError::Unavailable)?;
        Ok(self.read_all()?.get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), CredentialError> {
        let _guard = self.lock.lock().map_err(|_| CredentialError::Unavailable)?;
        let mut entries = self.read_all()?;
        entries.insert(account.to_string(), secret.to_string());
        self.write_all(&entries)
    }

    fn delete(&self, account: &str) -> Result<(), CredentialError> {
        let _guard = self.lock.lock().map_err(|_| CredentialError::Unavailable)?;
        let mut entries = self.read_all()?;
        if entries.remove(account).is_some() {
            self.write_all(&entries)?;
        }
        Ok(())
    }

    fn location(&self) -> StoreLocation {
        StoreLocation::File(self.path.clone())
    }
}

// ── Desktop keyring ──────────────────────────────────────────────────────────

/// The desktop keyring through the Secret Service API.
pub struct KeyringStore {
    service: String,
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self {
            service: KEYRING_SERVICE.to_string(),
        }
    }
}

impl KeyringStore {
    fn entry(&self, account: &str) -> Result<keyring::Entry, CredentialError> {
        keyring::Entry::new(&self.service, account).map_err(|_| CredentialError::Unavailable)
    }

    /// `true` when the keyring answers (an empty answer counts).
    pub fn is_available(&self) -> bool {
        matches!(
            self.entry("availability-check").map(|e| e.get_password()),
            Ok(Ok(_)) | Ok(Err(keyring::Error::NoEntry))
        )
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<String>, CredentialError> {
        match self.entry(account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(CredentialError::Unavailable),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), CredentialError> {
        self.entry(account)?
            .set_password(secret)
            .map_err(|_| CredentialError::Unavailable)
    }

    fn delete(&self, account: &str) -> Result<(), CredentialError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(CredentialError::Unavailable),
        }
    }

    fn location(&self) -> StoreLocation {
        StoreLocation::Keyring
    }
}

// ── Keyring first, file as fallback ──────────────────────────────────────────

/// Uses `primary` (the keyring) when it answers, else `fallback` (the `0600` file).
/// Which one is decided on first use (off the UI thread) and kept for the session.
/// Reading also looks in the file, so a key saved while the keyring was unavailable is
/// still found; deleting removes it from both.
pub struct FallbackStore {
    primary: Box<dyn SecretStore>,
    fallback: Box<dyn SecretStore>,
    probe: Box<dyn Fn() -> bool + Send + Sync>,
    primary_ok: OnceLock<bool>,
}

impl FallbackStore {
    pub fn new(
        primary: Box<dyn SecretStore>,
        fallback: Box<dyn SecretStore>,
        probe: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            primary,
            fallback,
            probe,
            primary_ok: OnceLock::new(),
        }
    }

    /// The desktop keyring, falling back to `credentials.json`.
    pub fn system() -> Self {
        let keyring = KeyringStore::default();
        Self::new(
            Box::new(KeyringStore::default()),
            Box::new(FileStore::in_config_dir()),
            Box::new(move || keyring.is_available()),
        )
    }

    fn primary_ok(&self) -> bool {
        *self.primary_ok.get_or_init(|| (self.probe)())
    }
}

impl SecretStore for FallbackStore {
    fn get(&self, account: &str) -> Result<Option<String>, CredentialError> {
        if self.primary_ok() {
            if let Some(secret) = self.primary.get(account)? {
                return Ok(Some(secret));
            }
        }
        self.fallback.get(account)
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), CredentialError> {
        if self.primary_ok() && self.primary.set(account, secret).is_ok() {
            // Do not leave an older copy behind in the file.
            let _ = self.fallback.delete(account);
            return Ok(());
        }
        self.fallback.set(account, secret)
    }

    fn delete(&self, account: &str) -> Result<(), CredentialError> {
        let primary = if self.primary_ok() {
            self.primary.delete(account)
        } else {
            Ok(())
        };
        let fallback = self.fallback.delete(account);
        primary.and(fallback)
    }

    fn location(&self) -> StoreLocation {
        match self.primary_ok.get() {
            Some(true) => self.primary.location(),
            Some(false) => self.fallback.location(),
            None => StoreLocation::Unknown,
        }
    }
}

// ── Cached access for the UI ─────────────────────────────────────────────────

/// Secrets for the app: a store plus a cache, so the UI thread never waits on D-Bus.
/// Reads and writes run on background threads; results arrive through channels.
#[derive(Clone)]
pub struct Credentials {
    store: Arc<dyn SecretStore>,
    cache: Arc<Mutex<HashMap<String, Secret>>>,
}

impl Credentials {
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self {
            store,
            cache: Arc::default(),
        }
    }

    /// The desktop keyring with the file fallback.
    pub fn system() -> Self {
        Self::new(Arc::new(FallbackStore::system()))
    }

    /// In memory (tests, previews).
    pub fn in_memory() -> Self {
        Self::new(Arc::new(MemoryStore::default()))
    }

    /// The cached secret of `account` (`None` until [`Self::preload`] read it).
    pub fn cached(&self, account: &str) -> Option<Secret> {
        self.cache.lock().ok()?.get(account).cloned()
    }

    pub fn location(&self) -> StoreLocation {
        self.store.location()
    }

    /// Reads `accounts` into the cache now (blocking; call off the UI thread).
    pub fn load_now(&self, accounts: &[String]) {
        for account in accounts {
            if let Ok(Some(secret)) = self.store.get(account) {
                if let Ok(mut cache) = self.cache.lock() {
                    cache.insert(account.clone(), Secret::new(secret));
                }
            }
        }
    }

    /// Reads `accounts` into the cache on a background thread; `done` runs afterwards
    /// (to repaint).
    pub fn preload(&self, accounts: Vec<String>, done: impl FnOnce() + Send + 'static) {
        if accounts.is_empty() {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            this.load_now(&accounts);
            done();
        });
    }

    /// Stores `secret` for `account` (blocking).
    ///
    /// # Errors
    /// No store could be used.
    pub fn save_now(&self, account: &str, secret: &str) -> Result<StoreLocation, CredentialError> {
        self.store.set(account, secret)?;
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(account.to_string(), Secret::new(secret));
        }
        Ok(self.store.location())
    }

    /// Deletes `account` everywhere (blocking).
    ///
    /// # Errors
    /// No store could be used.
    pub fn remove_now(&self, account: &str) -> Result<(), CredentialError> {
        if let Ok(mut cache) = self.cache.lock() {
            cache.remove(account);
        }
        self.store.delete(account)
    }

    /// [`Self::save_now`] on a background thread.
    pub fn save(
        &self,
        account: String,
        secret: String,
    ) -> Receiver<Result<StoreLocation, CredentialError>> {
        let (tx, rx) = mpsc::channel();
        let this = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(this.save_now(&account, &secret));
        });
        rx
    }

    /// [`Self::remove_now`] on a background thread.
    pub fn remove(&self, account: String) -> Receiver<Result<(), CredentialError>> {
        let (tx, rx) = mpsc::channel();
        let this = self.clone();
        std::thread::spawn(move || {
            let _ = tx.send(this.remove_now(&account));
        });
        rx
    }
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("location", &self.store.location())
            .finish_non_exhaustive()
    }
}

/// Keyring accounts the settings refer to (what to read at start-up).
pub fn referenced_accounts(s: &crate::audio_devices::AppSettings) -> Vec<String> {
    [
        &s.openai_key_ref,
        &s.remote_key_ref,
        &s.openrouter_key_ref,
        &s.chatgpt_session_ref,
    ]
    .into_iter()
    .filter(|r| !r.trim().is_empty())
    .cloned()
    .collect()
}

/// Moves a local-server key found in `settings.toml` (older versions) into the store.
/// Returns `true` when the settings changed and must be saved. If the store fails, the
/// key stays where it was (nothing is lost) and the next start tries again.
pub fn migrate_plaintext_key(
    s: &mut crate::audio_devices::AppSettings,
    credentials: &Credentials,
) -> bool {
    let key = s.openai_api_key.trim().to_string();
    if key.is_empty() {
        return false;
    }
    if credentials.save_now(ACCOUNT_LOCAL_SERVER, &key).is_err() {
        return false;
    }
    s.openai_api_key.clear();
    s.openai_key_ref = ACCOUNT_LOCAL_SERVER.to_string();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_plaintext_keys_move_to_the_store_and_leave_the_settings_file() {
        use crate::audio_devices::AppSettings;
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "openai_api_key = \"sk-old\"\n").expect("write");
        let mut s = AppSettings::load_from(&path);
        assert_eq!(s.openai_api_key, "sk-old");
        let creds = Credentials::in_memory();
        assert!(migrate_plaintext_key(&mut s, &creds));
        assert_eq!(s.openai_key_ref, ACCOUNT_LOCAL_SERVER);
        assert_eq!(
            creds.cached(ACCOUNT_LOCAL_SERVER),
            Some(Secret::new("sk-old"))
        );
        assert_eq!(referenced_accounts(&s), [ACCOUNT_LOCAL_SERVER]);
        assert!(!migrate_plaintext_key(&mut s, &creds));
        s.save_to(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(!text.contains("sk-old"));
        assert!(!text.contains("openai_api_key"));
        assert!(text.contains("openai_key_ref = \"openai-local\""));
    }

    #[test]
    fn settings_round_trip_keeps_references_but_never_secrets() {
        use crate::audio_devices::AppSettings;
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("settings.toml");
        let s = AppSettings {
            openai_api_key: "sk-should-not-be-written".into(),
            remote_base_url: "https://api.example.com/v1".into(),
            remote_key_ref: remote_account("api.example.com"),
            remote_approved_hosts: vec!["api.example.com".into()],
            openrouter_key_ref: ACCOUNT_OPENROUTER.into(),
            chatgpt_session_ref: ACCOUNT_CHATGPT.into(),
            chatgpt_client_id: "oaiapp_1".into(),
            ..AppSettings::default()
        };
        s.save_to(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(!text.contains("sk-should-not-be-written"));
        let back = AppSettings::load_from(&path);
        assert_eq!(back.remote_base_url, s.remote_base_url);
        assert_eq!(back.remote_key_ref, "remote:api.example.com");
        assert_eq!(back.remote_approved_hosts, ["api.example.com"]);
        assert_eq!(back.openrouter_key_ref, ACCOUNT_OPENROUTER);
        assert_eq!(back.chatgpt_client_id, "oaiapp_1");
        assert!(back.openai_api_key.is_empty());
    }

    #[test]
    fn secrets_never_show_in_debug_output() {
        let secret = Secret::new("sk-very-secret");
        assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
        let creds = Credentials::in_memory();
        creds.save_now("a", "sk-very-secret").expect("save");
        assert!(!format!("{creds:?}").contains("sk-very"));
    }

    #[test]
    fn the_memory_store_keeps_and_forgets() {
        let store = MemoryStore::default();
        assert_eq!(store.get("x"), Ok(None));
        store.set("x", "1").expect("set");
        assert_eq!(store.get("x"), Ok(Some("1".into())));
        store.delete("x").expect("delete");
        store.delete("x").expect("deleting twice is fine");
        assert_eq!(store.get("x"), Ok(None));
    }

    #[cfg(unix)]
    #[test]
    fn the_file_store_is_private_and_removed_when_empty() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("sub").join("credentials.json");
        let store = FileStore::new(&path);
        store.set("openrouter", "sk-or").expect("set");
        store.set("remote:api.example.com", "sk-r").expect("set");
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(store.get("openrouter"), Ok(Some("sk-or".into())));
        // A copy with wider permissions is tightened on read.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(store.get("missing"), Ok(None));
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        store.delete("openrouter").expect("delete");
        store.delete("remote:api.example.com").expect("delete");
        assert!(!path.exists());
        assert!(matches!(store.location(), StoreLocation::File(_)));
    }

    /// A store that always fails (keyring without a Secret Service).
    struct Broken;

    impl SecretStore for Broken {
        fn get(&self, _: &str) -> Result<Option<String>, CredentialError> {
            Err(CredentialError::Unavailable)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), CredentialError> {
            Err(CredentialError::Unavailable)
        }
        fn delete(&self, _: &str) -> Result<(), CredentialError> {
            Err(CredentialError::Unavailable)
        }
        fn location(&self) -> StoreLocation {
            StoreLocation::Keyring
        }
    }

    #[test]
    fn without_a_keyring_the_file_is_used_and_reported() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("credentials.json");
        let store = FallbackStore::new(
            Box::new(Broken),
            Box::new(FileStore::new(&path)),
            Box::new(|| false),
        );
        assert_eq!(store.location(), StoreLocation::Unknown);
        store.set("openrouter", "k").expect("set");
        assert_eq!(store.location(), StoreLocation::File(path.clone()));
        assert_eq!(store.get("openrouter"), Ok(Some("k".into())));
        store.delete("openrouter").expect("delete");
        assert_eq!(store.get("openrouter"), Ok(None));
    }

    #[test]
    fn with_a_keyring_the_file_copy_is_dropped() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("credentials.json");
        let file = FileStore::new(&path);
        file.set("openrouter", "old").expect("set");
        let store = FallbackStore::new(
            Box::new(MemoryStore::default()),
            Box::new(FileStore::new(&path)),
            Box::new(|| true),
        );
        // Found in the file until it is saved again.
        assert_eq!(store.get("openrouter"), Ok(Some("old".into())));
        store.set("openrouter", "new").expect("set");
        assert_eq!(store.location(), StoreLocation::Memory);
        assert_eq!(store.get("openrouter"), Ok(Some("new".into())));
        assert!(!path.exists());
    }

    #[test]
    fn the_cache_follows_saves_and_removals() {
        let creds = Credentials::in_memory();
        assert_eq!(creds.cached("openrouter"), None);
        let location = creds
            .save("openrouter".into(), "k".into())
            .recv()
            .expect("answer");
        assert_eq!(location, Ok(StoreLocation::Memory));
        assert_eq!(creds.cached("openrouter"), Some(Secret::new("k")));
        creds
            .remove("openrouter".into())
            .recv()
            .expect("answer")
            .expect("removed");
        assert_eq!(creds.cached("openrouter"), None);
        creds.save_now("x", "1").expect("save");
        let other = Credentials::new(creds.store.clone());
        other.load_now(&["x".to_string(), "missing".to_string()]);
        assert_eq!(other.cached("x"), Some(Secret::new("1")));
        assert_eq!(other.cached("missing"), None);
    }

    #[test]
    fn remote_keys_are_bound_to_their_host() {
        assert_eq!(
            remote_account(" API.Example.com "),
            "remote:api.example.com"
        );
        assert_ne!(remote_account("a.example"), remote_account("b.example"));
    }
}
