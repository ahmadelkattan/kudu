use std::path::PathBuf;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// The key does not open the file: wrong key, or not a database this product made.
    #[error("the database at {0} could not be opened with this key")]
    WrongKey(PathBuf),
    /// SQLite is linked without SQLCipher, so `PRAGMA key` would silently do nothing.
    #[error("SQLCipher is not available; refusing to open an unencrypted database")]
    NoEncryption,
    /// A database file exists but its key is gone (for example after an interrupted wipe).
    /// Nothing can decrypt it; the caller must wipe it explicitly.
    #[error("a database exists at {0} but its key is missing from the key store")]
    KeyMissing(PathBuf),
    #[error("the database schema version {found} is newer than this build supports ({supported})")]
    SchemaTooNew { found: i64, supported: i64 },
    #[error("key store error: {0}")]
    KeyStore(String),
    #[error("invalid input: {0}")]
    Invalid(String),
}
