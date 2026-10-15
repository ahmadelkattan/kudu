//! The login item: a LaunchAgent plist in `~/Library/LaunchAgents`, loaded into the user's GUI
//! session with `launchctl bootstrap gui/<uid>` (`SMAppService` needs macOS 13; this runs on 12).
//! `RunAtLoad` starts it at login, `KeepAlive` restarts it if it dies.

use crate::paths::launch_agent_plist;
use kudu_brand::ACTIVE;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// This build's label (the bundle id).
pub const LABEL: &str = ACTIVE.launchd_label();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub label: String,
    /// The binary inside the app bundle, so the Accessibility grant and the Keychain rule apply
    /// to it.
    pub program: PathBuf,
    /// Arguments after the program: `daemon` and any options.
    pub args: Vec<String>,
    pub log: PathBuf,
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

impl Agent {
    pub fn plist(&self) -> String {
        let mut args = format!(
            "        <string>{}</string>\n",
            xml_escape(&self.program.to_string_lossy())
        );
        for a in &self.args {
            args.push_str(&format!("        <string>{}</string>\n", xml_escape(a)));
        }
        let log = xml_escape(&self.log.to_string_lossy());
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{args}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
            label = xml_escape(&self.label),
        )
    }
}

pub fn plist_path(label: &str) -> std::io::Result<PathBuf> {
    Ok(launch_agent_plist(&crate::paths::home()?, label))
}

fn domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}

fn launchctl(args: &[&str]) -> std::io::Result<(bool, String)> {
    let out = Command::new("/bin/launchctl").args(args).output()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok((out.status.success(), text.trim().to_string()))
}

/// How long a reinstall waits for the running daemon to stop: it flushes first.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Writes the plist and (re)loads it. A running copy is stopped first, and the new one is
/// loaded only once launchd has let go of the old job and the old daemon has released its store
/// lock (`lock`): loading the label again while the old job is still being torn down fails with
/// "5: Input/output error" (the reinstall of 15 Oct).
pub fn install(agent: &Agent, lock: &Path) -> Result<PathBuf, String> {
    let path = plist_path(&agent.label).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    if let Some(dir) = agent.log.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    stop(&agent.label, Some(lock), STOP_TIMEOUT)?;
    std::fs::write(&path, agent.plist()).map_err(|e| e.to_string())?;
    bootstrap(&path)?;
    Ok(path)
}

/// Stops the agent if launchd has it, then waits until launchd has unloaded it and, if `lock`
/// is given, until the daemon has released that store lock (it holds it until it exits).
/// Returns whether it was loaded.
pub fn stop(label: &str, lock: Option<&Path>, timeout: Duration) -> Result<bool, String> {
    let was_loaded = loaded(label);
    if was_loaded {
        let _ = launchctl(&["bootout", &format!("{}/{label}", domain())]);
    }
    let deadline = Instant::now() + timeout;
    while loaded(label) {
        if Instant::now() > deadline {
            return Err(format!(
                "launchd still has {label} {} s after it was asked to stop it",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Some(lock) = lock {
        loop {
            match crate::lock::try_lock(lock) {
                Ok(Some(_free)) => break,
                Ok(None) if Instant::now() <= deadline => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                Ok(None) => {
                    return Err(format!(
                        "the daemon still holds {} {} s after launchd stopped it",
                        lock.display(),
                        timeout.as_secs()
                    ))
                }
                Err(e) => return Err(format!("cannot check {}: {e}", lock.display())),
            }
        }
    }
    Ok(was_loaded)
}

/// Whether launchd has the agent loaded (running or not).
pub fn loaded(label: &str) -> bool {
    launchctl(&["print", &format!("{}/{label}", domain())]).is_ok_and(|(ok, _)| ok)
}

/// Stops the agent and unloads it, if it is loaded. Its plist stays.
pub fn bootout(label: &str) -> Result<(), String> {
    if !loaded(label) {
        return Ok(());
    }
    let (ok, text) =
        launchctl(&["bootout", &format!("{}/{label}", domain())]).map_err(|e| e.to_string())?;
    if !ok && loaded(label) {
        return Err(format!("launchctl bootout {label} failed: {text}"));
    }
    Ok(())
}

/// Loads (and so starts) the agent described by the plist at `path`. launchd can refuse for a
/// moment after the same label was unloaded ("5: Input/output error"), so a refusal is retried
/// for a few seconds.
pub fn bootstrap(path: &Path) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (ok, text) = launchctl(&["bootstrap", &domain(), &path.to_string_lossy()])
            .map_err(|e| e.to_string())?;
        if ok {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("launchctl bootstrap failed: {text}"));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Stops the agent, waits for it to let go of `lock` (its store lock), and removes its plist.
/// The data stays (`wipe` removes it).
pub fn uninstall(label: &str, lock: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let path = plist_path(label).map_err(|e| e.to_string())?;
    stop(label, lock, STOP_TIMEOUT)?;
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        Ok(Some(path))
    } else {
        Ok(None)
    }
}

/// The agent's pid, if launchd has it running.
pub fn running_pid(label: &str) -> Option<u32> {
    let (ok, text) = launchctl(&["print", &format!("{}/{label}", domain())]).ok()?;
    if !ok {
        return None;
    }
    text.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("pid = "))
        .and_then(|p| p.trim().parse().ok())
}

/// Whether `exe` sits inside an app bundle (`….app/Contents/MacOS/…`).
pub fn inside_app_bundle(exe: &Path) -> bool {
    let parts: Vec<_> = exe.components().collect();
    parts.windows(3).any(|w| {
        w[0].as_os_str().to_string_lossy().ends_with(".app")
            && w[1].as_os_str() == "Contents"
            && w[2].as_os_str() == "MacOS"
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{app_bundle_in, bundle_binary};
    use kudu_brand::BIN;

    #[test]
    fn the_plist_keeps_the_daemon_alive_at_login() {
        let home = Path::new("/Users/a");
        let program = bundle_binary(&app_bundle_in(home, ACTIVE.app_bundle));
        let log = crate::paths::macos_log_dir(home, ACTIVE.folder).join(crate::paths::LOG_FILE);
        let a = Agent {
            label: LABEL.into(),
            program: program.clone(),
            args: vec!["daemon".into(), "--db".into(), "/tmp/x & <y>.db".into()],
            log: log.clone(),
        };
        let p = a.plist();
        let string = |v: &str| format!("<string>{v}</string>");
        assert!(p.contains(&format!(
            "<key>Label</key>\n    {}",
            string(ACTIVE.bundle_id)
        )));
        assert!(p.contains("<key>RunAtLoad</key>\n    <true/>"));
        assert!(p.contains("<key>KeepAlive</key>\n    <true/>"));
        assert!(p.contains(&string(&program.to_string_lossy())));
        assert!(p.contains(&format!(
            "<key>StandardErrorPath</key>\n    {}",
            string(&log.to_string_lossy())
        )));
        assert!(
            p.contains("<string>/tmp/x &amp; &lt;y&gt;.db</string>"),
            "escaped"
        );
        assert!(p.contains("<string>Aqua</string>"));
        // The program is the active build's binary in its app, the log in its folder.
        assert!(program.starts_with(format!("/Users/a/Applications/{}", ACTIVE.app_bundle)));
        assert!(program.ends_with(format!("Contents/MacOS/{BIN}")));
        assert!(log.starts_with(format!("/Users/a/Library/Logs/{}", ACTIVE.folder)));
        // Nothing of the old name, in any case.
        let lower = p.to_lowercase();
        for old in [
            kudu_brand::LEGACY_LABEL,
            kudu_brand::LEGACY_FOLDER,
            kudu_brand::LEGACY_DISPLAY_NAME,
        ] {
            assert!(!lower.contains(&old.to_lowercase()), "{old} in the plist");
        }
        // A plist the system's own parser accepts.
        #[cfg(target_os = "macos")]
        {
            let t = tempfile::tempdir().unwrap();
            let f = t.path().join("a.plist");
            std::fs::write(&f, &p).unwrap();
            let out = Command::new("/usr/bin/plutil")
                .arg("-lint")
                .arg(&f)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
    }

    #[test]
    fn stop_waits_for_the_daemon_to_let_go_of_its_store_lock() {
        // The daemon holds the lock until it has flushed and exited; a new one loaded before
        // that would find the store taken.
        let t = tempfile::tempdir().unwrap();
        let lock = t.path().join(kudu_brand::LOCK_FILE);
        let held = crate::lock::try_lock(&lock).unwrap().unwrap();
        let start = std::time::Instant::now();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(held);
        });
        let label = format!("{LABEL}.not-loaded-test");
        assert_eq!(
            stop(&label, Some(&lock), Duration::from_secs(10)),
            Ok(false)
        );
        assert!(
            start.elapsed() >= Duration::from_millis(400),
            "returned before the lock was free"
        );
        release.join().unwrap();
        // A lock that stays held is an error, not a hang.
        let _again = crate::lock::try_lock(&lock).unwrap().unwrap();
        let other = t.path().join("other.lock");
        let _held2 = crate::lock::try_lock(&other).unwrap().unwrap();
        assert!(stop(&label, Some(&other), Duration::from_millis(300)).is_err());
    }

    #[test]
    fn app_bundle_paths() {
        let home = Path::new("/Users/a");
        assert!(inside_app_bundle(&bundle_binary(&app_bundle_in(
            home,
            ACTIVE.app_bundle
        ))));
        assert!(!inside_app_bundle(
            &home.join("src/target/release").join(BIN)
        ));
        assert_eq!(
            launch_agent_plist(home, LABEL),
            home.join(format!("Library/LaunchAgents/{}.plist", ACTIVE.bundle_id))
        );
    }
}
