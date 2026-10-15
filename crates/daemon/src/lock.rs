//! One daemon per store: an exclusive lock on `daemon.lock` beside the database (`flock` on Unix,
//! `LockFileEx` on Windows), held for the daemon's lifetime. The CLI takes the same lock while it
//! opens the store directly, so the two never write at once. The OS drops the lock when the
//! process dies, even on `kill -9` or `taskkill /F`.

use std::fs::File;
use std::io;
use std::path::Path;

pub struct StoreLock {
    _file: File,
}

/// Takes the lock without waiting. `Ok(None)` means someone else holds it.
pub fn try_lock(path: &Path) -> io::Result<Option<StoreLock>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Ok(None);
            }
            return Err(err);
        }
    }
    #[cfg(windows)]
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(e)) => return Err(e),
    }
    Ok(Some(StoreLock { _file: file }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join(kudu_brand::LOCK_FILE);
        let a = try_lock(&p).unwrap();
        assert!(a.is_some());
        assert!(
            try_lock(&p).unwrap().is_none(),
            "a second holder is refused"
        );
        drop(a);
        // Another test forking a process at that moment can hold a copy of the descriptor
        // until the child execs (it is close-on-exec), so allow a moment.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while try_lock(&p).unwrap().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "free again once dropped"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
