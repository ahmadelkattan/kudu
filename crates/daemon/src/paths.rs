//! Where everything lives. The database decides the data directory; the socket and the lock
//! file sit beside it, so a second store (tests, `--db`) gets its own daemon and socket.

use kudu_brand::{Names, ACTIVE};
use std::io;
use std::path::{Path, PathBuf};

pub use kudu_brand::{DB_FILE, LOCK_FILE, LOG_FILE, SOCKET_FILE};
/// macOS refuses Unix socket paths longer than this (`sun_path` is 104 bytes, with the NUL).
pub const MAX_SOCKET_PATH: usize = 103;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub dir: PathBuf,
    pub db: PathBuf,
    pub socket: PathBuf,
    pub lock: PathBuf,
}

impl Paths {
    pub fn for_db(db: &Path) -> Paths {
        let dir = db
            .parent()
            .map(Path::to_path_buf)
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("."));
        Paths {
            socket: dir.join(SOCKET_FILE),
            lock: dir.join(LOCK_FILE),
            db: db.to_path_buf(),
            dir,
        }
    }

    /// Creates the data directory if needed, private (0700): the socket and the database inside
    /// are then out of reach of other users even before their own modes apply. The product's own
    /// default directory is made private even if it already existed; a directory someone chose
    /// with `--db` that already existed (a home folder, say) is left as it is, and the files'
    /// own modes (0600, from umask 077) protect them there.
    pub fn ensure_dir(&self) -> io::Result<()> {
        #[cfg(unix)]
        let existed = self.dir.is_dir();
        std::fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        if !existed || self.is_default_dir() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn is_default_dir(&self) -> bool {
        default_db()
            .ok()
            .and_then(|d| d.parent().map(Path::to_path_buf))
            .is_some_and(|d| d == self.dir)
    }

    pub fn socket_path_fits(&self) -> bool {
        self.socket.as_os_str().len() <= MAX_SOCKET_PATH
    }
}

pub fn home() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

/// The data folder on macOS for one set of names: `~/Library/Application Support/<folder>`.
pub fn macos_data_dir(home: &Path, folder: &str) -> PathBuf {
    home.join("Library/Application Support").join(folder)
}

/// The log folder on macOS for one set of names: `~/Library/Logs/<folder>`.
pub fn macos_log_dir(home: &Path, folder: &str) -> PathBuf {
    home.join("Library/Logs").join(folder)
}

/// `~/Library/LaunchAgents/<label>.plist` under `home`.
pub fn launch_agent_plist(home: &Path, label: &str) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{label}.plist"))
}

/// An app bundle in `~/Applications` under `home`.
pub fn app_bundle_in(home: &Path, app_bundle: &str) -> PathBuf {
    home.join("Applications").join(app_bundle)
}

/// The binary inside an app bundle.
pub fn bundle_binary(app: &Path) -> PathBuf {
    app.join("Contents/MacOS").join(kudu_brand::BIN)
}

/// The data folder for `names` on this OS: `~/Library/Application Support/<folder>` on macOS,
/// `%APPDATA%\<folder>` on Windows, `$XDG_DATA_HOME/<folder_linux>` (else
/// `~/.local/share/<folder_linux>`) elsewhere.
pub fn data_dir(names: &Names) -> io::Result<PathBuf> {
    if cfg!(target_os = "macos") {
        Ok(macos_data_dir(&home()?, names.folder))
    } else if cfg!(target_os = "windows") {
        let appdata =
            std::env::var_os("APPDATA").ok_or_else(|| io::Error::other("APPDATA is not set"))?;
        Ok(PathBuf::from(appdata).join(names.folder))
    } else if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|x| !x.is_empty()) {
        Ok(PathBuf::from(xdg).join(names.folder_linux))
    } else {
        Ok(home()?.join(".local/share").join(names.folder_linux))
    }
}

/// The default database: [`DB_FILE`] in this build's data folder ([`data_dir`]).
pub fn default_db() -> io::Result<PathBuf> {
    Ok(data_dir(&ACTIVE)?.join(DB_FILE))
}

/// The daemon's log, written by launchd from its stderr: [`LOG_FILE`] in
/// `~/Library/Logs/<folder>`. It holds operational messages only, never captured data.
pub fn default_log() -> io::Result<PathBuf> {
    Ok(macos_log_dir(&home()?, ACTIVE.folder).join(LOG_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_and_lock_sit_beside_the_database() {
        let p = Paths::for_db(&Path::new("/x/y").join(DB_FILE));
        assert_eq!(p.dir, Path::new("/x/y"));
        assert_eq!(p.socket, Path::new("/x/y").join(SOCKET_FILE));
        assert_eq!(p.lock, Path::new("/x/y").join(LOCK_FILE));
        assert_eq!(Paths::for_db(Path::new(DB_FILE)).dir, Path::new("."));
        assert!(p.socket_path_fits());
        let long = Paths::for_db(&Path::new("/").join("d".repeat(120)).join(DB_FILE));
        assert!(!long.socket_path_fits());
    }

    #[cfg(unix)]
    #[test]
    fn the_data_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = Paths::for_db(&t.path().join("data").join(DB_FILE));
        p.ensure_dir().unwrap();
        let mode = std::fs::metadata(&p.dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "a new directory is private");
        // A directory that already existed and isn't the default one (a home folder chosen with
        // --db, say) is never re-moded.
        std::fs::set_permissions(&p.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.ensure_dir().unwrap();
        let mode = std::fs::metadata(&p.dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "someone else's directory is left alone");
    }

    #[test]
    fn the_default_store_is_named_by_the_brand() {
        let db = default_db().unwrap();
        assert_eq!(db.file_name().unwrap(), DB_FILE);
        let dir = db
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            dir == ACTIVE.folder || dir == ACTIVE.folder_linux,
            "{dir} is the active build's folder"
        );
        #[cfg(target_os = "macos")]
        {
            let home = home().unwrap();
            assert_eq!(db, macos_data_dir(&home, ACTIVE.folder).join(DB_FILE));
            assert_eq!(
                default_log().unwrap(),
                macos_log_dir(&home, ACTIVE.folder).join(LOG_FILE)
            );
        }
    }
}
