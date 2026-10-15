//! The database key: 32 random bytes, generated on first run, kept in the OS key store.

use crate::{Error, Result};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use zeroize::{Zeroize, Zeroizing};

pub const KEY_LEN: usize = 32;

/// A raw SQLCipher key. Zeroed when dropped; never printed.
#[derive(Clone)]
pub struct Key([u8; KEY_LEN]);

impl Key {
    pub fn generate() -> Result<Key> {
        let mut bytes = [0u8; KEY_LEN];
        getrandom::fill(&mut bytes).map_err(|e| Error::KeyStore(format!("no randomness: {e}")))?;
        Ok(Key(bytes))
    }

    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Key {
        Key(bytes)
    }

    pub fn bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    pub fn to_hex(&self) -> Zeroizing<String> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut s = Zeroizing::new(String::with_capacity(KEY_LEN * 2));
        for b in self.0 {
            s.push(HEX[(b >> 4) as usize] as char);
            s.push(HEX[(b & 15) as usize] as char);
        }
        s
    }

    pub fn from_hex(hex: &str) -> Result<Key> {
        let hex = hex.trim().as_bytes();
        if hex.len() != KEY_LEN * 2 {
            return Err(Error::KeyStore("a key is 64 hex characters".into()));
        }
        let nibble = |c: u8| match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(Error::KeyStore("a key is 64 hex characters".into())),
        };
        let mut bytes = [0u8; KEY_LEN];
        for (i, pair) in hex.chunks(2).enumerate() {
            bytes[i] = nibble(pair[0])? << 4 | nibble(pair[1])?;
        }
        Ok(Key(bytes))
    }

    fn from_slice(bytes: &[u8]) -> Result<Key> {
        let arr: [u8; KEY_LEN] = bytes
            .try_into()
            .map_err(|_| Error::KeyStore("stored key has the wrong length".into()))?;
        Ok(Key(arr))
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        self.0
            .iter()
            .zip(other.0.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

/// Where the key lives.
pub trait KeyProvider {
    /// The stored key, or `None` if there is none yet.
    fn load(&self) -> Result<Option<Key>>;
    fn store(&self, key: &Key) -> Result<()>;
    /// Removes the key. Succeeds if there was none.
    fn delete(&self) -> Result<()>;
    fn describe(&self) -> String;
}

/// Loads the key, creating and storing a new one if none exists. Returns whether it was new.
pub fn load_or_create(provider: &dyn KeyProvider) -> Result<(Key, bool)> {
    if let Some(key) = provider.load()? {
        return Ok((key, false));
    }
    let key = Key::generate()?;
    provider.store(&key)?;
    // Read it back, so a key store that silently drops writes fails now, not after data is
    // written with a key nobody kept.
    match provider.load()? {
        Some(k) if k == key => Ok((key, true)),
        _ => Err(Error::KeyStore(format!(
            "{} did not keep the new key",
            provider.describe()
        ))),
    }
}

/// Keeps the key in memory. Clones share the slot, so a test can "restart" with the same key
/// store. For tests and CI: never shows a dialog.
#[derive(Clone, Default)]
pub struct MemoryKeyProvider {
    slot: Arc<Mutex<Option<Key>>>,
}

impl MemoryKeyProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_key(key: Key) -> Self {
        MemoryKeyProvider {
            slot: Arc::new(Mutex::new(Some(key))),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Key>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl KeyProvider for MemoryKeyProvider {
    fn load(&self) -> Result<Option<Key>> {
        Ok(self.slot().clone())
    }
    fn store(&self, key: &Key) -> Result<()> {
        *self.slot() = Some(key.clone());
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        *self.slot() = None;
        Ok(())
    }
    fn describe(&self) -> String {
        "in-memory test key store".into()
    }
}

/// Keeps the key as hex in a file. **Development only**: for the dev CLI, the budget harness
/// and CI, where the OS key store would need a person to click. Never for real data.
pub struct DevFileKeyProvider {
    path: PathBuf,
}

impl DevFileKeyProvider {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        DevFileKeyProvider { path: path.into() }
    }
}

impl KeyProvider for DevFileKeyProvider {
    fn load(&self) -> Result<Option<Key>> {
        match std::fs::read_to_string(&self.path) {
            Ok(s) => Key::from_hex(&Zeroizing::new(s)).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn store(&self, key: &Key) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        opts.open(&self.path)?.write_all(key.to_hex().as_bytes())?;
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
    fn describe(&self) -> String {
        format!("dev key file {}", self.path.display())
    }
}

/// The OS key store: the login Keychain on macOS, Credential Manager on Windows. On other
/// systems (Linux runs CI only) it reports that it is unsupported.
pub struct KeychainKeyProvider {
    service: String,
    account: String,
}

impl KeychainKeyProvider {
    /// This build's service: its bundle id.
    pub const SERVICE: &'static str = kudu_brand::ACTIVE.keychain_service();

    /// `account` names the database, so tests and profiles never share a key.
    pub fn new(account: impl Into<String>) -> Self {
        Self::with_service(Self::SERVICE, account)
    }

    /// An item under another service: the old dev install's, for the migration.
    pub fn with_service(service: impl Into<String>, account: impl Into<String>) -> Self {
        KeychainKeyProvider {
            service: service.into(),
            account: account.into(),
        }
    }

    /// The Windows Credential Manager target: this build's `credential_target(account)` from
    /// the brand, or `<service>:<account>` for another service.
    pub fn credential_target(&self) -> String {
        if self.service == Self::SERVICE {
            kudu_brand::ACTIVE.credential_target(&self.account)
        } else {
            format!("{}:{}", self.service, self.account)
        }
    }

    #[cfg(target_os = "macos")]
    fn entry(&self) -> Result<keyring_core::Entry> {
        use keyring_core::api::CredentialStoreApi;
        let store = apple_native_keyring_store::keychain::Store::new().map_err(key_store_err)?;
        store
            .build(&self.service, &self.account, None)
            .map_err(key_store_err)
    }

    /// A generic credential with an explicit target name, persisted on this machine only
    /// (`Local`): the key never roams to another computer with a roaming profile.
    #[cfg(target_os = "windows")]
    fn entry(&self) -> Result<keyring_core::Entry> {
        use keyring_core::api::CredentialStoreApi;
        let store = windows_native_keyring_store::Store::new().map_err(key_store_err)?;
        let target = self.credential_target();
        let mods = std::collections::HashMap::from([
            ("target", target.as_str()),
            ("persistence", "Local"),
        ]);
        store
            .build(&self.service, &self.account, Some(&mods))
            .map_err(key_store_err)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn entry(&self) -> Result<NoKeychain> {
        Err(Error::KeyStore(
            "no OS key store on this platform; use a dev key file".into(),
        ))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct NoKeychain;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl NoKeychain {
    fn get_secret(&self) -> Result<Vec<u8>, keyring_core::Error> {
        Err(keyring_core::Error::NoEntry)
    }
    fn set_secret(&self, _: &[u8]) -> Result<(), keyring_core::Error> {
        Err(keyring_core::Error::NoEntry)
    }
    fn delete_credential(&self) -> Result<(), keyring_core::Error> {
        Err(keyring_core::Error::NoEntry)
    }
}

fn key_store_err(e: keyring_core::Error) -> Error {
    Error::KeyStore(e.to_string())
}

impl KeyProvider for KeychainKeyProvider {
    fn load(&self) -> Result<Option<Key>> {
        match self.entry()?.get_secret() {
            Ok(bytes) => Key::from_slice(&Zeroizing::new(bytes)).map(Some),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(key_store_err(e)),
        }
    }
    fn store(&self, key: &Key) -> Result<()> {
        self.entry()?.set_secret(key.bytes()).map_err(key_store_err)
    }
    fn delete(&self) -> Result<()> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(key_store_err(e)),
        }
    }
    fn describe(&self) -> String {
        if cfg!(target_os = "windows") {
            return format!(
                "Windows Credential Manager (target {})",
                self.credential_target()
            );
        }
        format!(
            "OS key store (service {}, account {})",
            self.service, self.account
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip_and_debug_hides_bytes() {
        let k = Key::generate().unwrap();
        assert_eq!(Key::from_hex(&k.to_hex()).unwrap(), k);
        assert_eq!(format!("{k:?}"), "Key(..)");
        assert!(Key::from_hex("abc").is_err());
        assert!(Key::from_hex(&"zz".repeat(32)).is_err());
        assert_ne!(Key::generate().unwrap(), k);
    }

    #[test]
    fn load_or_create_keeps_one_key() {
        let p = MemoryKeyProvider::new();
        let (a, new_a) = load_or_create(&p).unwrap();
        let (b, new_b) = load_or_create(&p).unwrap();
        assert!(new_a && !new_b);
        assert_eq!(a, b);
        p.delete().unwrap();
        assert!(p.load().unwrap().is_none());
    }

    #[test]
    fn the_credential_manager_target_is_the_brands() {
        let k = KeychainKeyProvider::new("default");
        assert_eq!(
            k.credential_target(),
            kudu_brand::ACTIVE.credential_target("default")
        );
        let other = KeychainKeyProvider::with_service("svc", "acct");
        assert_eq!(other.credential_target(), "svc:acct");
        if cfg!(target_os = "windows") {
            assert!(k
                .describe()
                .contains(&kudu_brand::ACTIVE.credential_target("default")));
        }
    }

    #[test]
    fn dev_file_provider() {
        let dir = tempfile::tempdir().unwrap();
        let p = DevFileKeyProvider::new(dir.path().join("k/dev.key"));
        assert!(p.load().unwrap().is_none());
        let (k, _) = load_or_create(&p).unwrap();
        assert_eq!(p.load().unwrap(), Some(k));
        p.delete().unwrap();
        p.delete().unwrap();
        assert!(p.load().unwrap().is_none());
    }
}
