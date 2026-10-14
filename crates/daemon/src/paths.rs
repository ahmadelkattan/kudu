//! Where everything lives. The database decides the data directory; the socket and the lock
//! file sit beside it, so a second store (tests, `--db`) gets its own daemon and socket.

use std::io;
use std::path::{Path, PathBuf};

pub const DB_FILE: &str = "solo.db";
pub const SOCKET_FILE: &str = "solo.sock";
pub const LOCK_FILE: &str = "daemon.lock";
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
    /// are then out of reach of other users even before their own modes apply. solo's own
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

fn home() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

/// The default database: `~/Library/Application Support/solo/solo.db` on macOS,
/// `%APPDATA%\solo\solo.db` on Windows, the XDG data directory elsewhere.
pub fn default_db() -> io::Result<PathBuf> {
    if cfg!(target_os = "macos") {
        Ok(home()?
            .join("Library/Application Support/solo")
            .join(DB_FILE))
    } else if cfg!(target_os = "windows") {
        let appdata =
            std::env::var_os("APPDATA").ok_or_else(|| io::Error::other("APPDATA is not set"))?;
        Ok(PathBuf::from(appdata).join("solo").join(DB_FILE))
    } else if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        Ok(PathBuf::from(xdg).join("solo").join(DB_FILE))
    } else {
        Ok(home()?.join(".local/share/solo").join(DB_FILE))
    }
}

/// The daemon's log, written by launchd from its stderr: `~/Library/Logs/solo/daemon.log`.
/// It holds operational messages only, never captured data.
pub fn default_log() -> io::Result<PathBuf> {
    Ok(home()?.join("Library/Logs/solo/daemon.log"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_and_lock_sit_beside_the_database() {
        let p = Paths::for_db(Path::new("/x/y/solo.db"));
        assert_eq!(p.dir, Path::new("/x/y"));
        assert_eq!(p.socket, Path::new("/x/y/solo.sock"));
        assert_eq!(p.lock, Path::new("/x/y/daemon.lock"));
        assert_eq!(Paths::for_db(Path::new("solo.db")).dir, Path::new("."));
        assert!(p.socket_path_fits());
        let long = Paths::for_db(&Path::new("/").join("d".repeat(120)).join("solo.db"));
        assert!(!long.socket_path_fits());
    }

    #[cfg(unix)]
    #[test]
    fn the_data_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let p = Paths::for_db(&t.path().join("data").join("solo.db"));
        p.ensure_dir().unwrap();
        let mode = std::fs::metadata(&p.dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "a new directory is private");
        // A directory that already existed and isn't solo's default (a home folder chosen with
        // --db, say) is never re-moded.
        std::fs::set_permissions(&p.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.ensure_dir().unwrap();
        let mode = std::fs::metadata(&p.dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "someone else's directory is left alone");
    }
}
