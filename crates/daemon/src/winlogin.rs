//! The login item on Windows, per user and without admin rights:
//!
//! - the binary is copied to `%LOCALAPPDATA%\Programs\<folder>` (a build in `target\` can't be
//!   replaced while it runs, and the login item must not run a build output);
//! - a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` starts
//!   `kudu daemon --supervise` at sign-in;
//! - the supervisor runs the daemon with no window and starts it again within a second or two
//!   when it dies (`run::supervise`), the equivalent of launchd's `KeepAlive`.
//!
//! A per-user scheduled task was the alternative; its restart-on-failure waits at least a
//! minute, and a logon trigger may need admin rights on some systems.

use crate::client::Client;
use crate::paths::{self, Paths};
use crate::proto::Request;
use crate::win;
use kudu_brand::{Names, BIN};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The installed binary for a login item: the default one in the install folder, a test
/// label's in a folder of its own beside it.
pub fn installed_exe(names: &Names, label: &str) -> std::io::Result<PathBuf> {
    let mut dir = paths::windows_install_dir(names)?;
    if label != names.windows_run_value() {
        dir = dir.join(label);
    }
    Ok(dir.join(format!("{BIN}.exe")))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Copies this binary to `dest` (unless it is already running from there).
pub fn install_binary(current: &Path, dest: &Path) -> Result<(), String> {
    if same_file(current, dest) {
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::copy(current, dest).map(|_| ()).map_err(|e| {
        format!(
            "cannot copy {} to {}: {e}",
            current.display(),
            dest.display()
        )
    })
}

/// The login item's command line: the installed binary, the store options, and
/// `daemon --supervise`.
pub fn login_command(exe: &Path, daemon_args: &[String]) -> String {
    win::command_line(exe, daemon_args)
}

/// Asks the daemon of this store to flush and stop, and waits (up to `limit`) until its pipe is
/// gone. `Ok(false)` if no daemon was running.
pub fn stop_daemon(paths: &Paths, limit: Duration) -> Result<bool, String> {
    let Some(mut c) = Client::connect(paths).map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let r = c.request(&Request::Shutdown).map_err(|e| e.to_string())?;
    if !r.ok {
        return Err(r
            .error
            .unwrap_or_else(|| "the daemon refused to stop".into()));
    }
    drop(c);
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        match Client::connect(paths) {
            Ok(None) => return Ok(true),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Err(format!(
        "the daemon did not stop within {} s",
        limit.as_secs()
    ))
}

/// Starts `exe daemon_args` (the supervisor) detached: no console, no window, outside the
/// caller's job where allowed.
pub fn start(exe: &Path, daemon_args: &[String]) -> Result<u32, String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(daemon_args);
    let child = win::spawn_detached(&mut cmd)
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_item_runs_the_installed_binary_under_the_supervisor() {
        let exe =
            installed_exe(&kudu_brand::ACTIVE, kudu_brand::ACTIVE.windows_run_value()).unwrap();
        assert!(exe.ends_with(
            Path::new("Programs")
                .join(kudu_brand::ACTIVE.folder)
                .join(format!("{BIN}.exe"))
        ));
        let test = installed_exe(&kudu_brand::ACTIVE, "e2e").unwrap();
        assert_ne!(test, exe, "a test install never replaces the real one");
        let cmd = login_command(&exe, &["daemon".into(), "--supervise".into()]);
        assert!(cmd.starts_with('"'), "the path has a space: {cmd}");
        assert!(cmd.ends_with(" daemon --supervise"), "{cmd}");
    }
}
