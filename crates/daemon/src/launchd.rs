//! The login item: a LaunchAgent plist in `~/Library/LaunchAgents`, loaded into the user's GUI
//! session with `launchctl bootstrap gui/<uid>` (`SMAppService` needs macOS 13; this runs on 12).
//! `RunAtLoad` starts it at login, `KeepAlive` restarts it if it dies.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const LABEL: &str = "app.solo.dev";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub label: String,
    /// The `solo` binary inside `Solo Dev.app`, so the Accessibility grant and the Keychain rule
    /// apply to it.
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
    let home = std::env::var_os("HOME").ok_or_else(|| std::io::Error::other("HOME is not set"))?;
    Ok(PathBuf::from(home)
        .join("Library/LaunchAgents")
        .join(format!("{label}.plist")))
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

/// Writes the plist and (re)loads it: an older copy is booted out first.
pub fn install(agent: &Agent) -> Result<PathBuf, String> {
    let path = plist_path(&agent.label).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    if let Some(dir) = agent.log.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let _ = launchctl(&["bootout", &format!("{}/{}", domain(), agent.label)]);
    std::fs::write(&path, agent.plist()).map_err(|e| e.to_string())?;
    let (ok, text) =
        launchctl(&["bootstrap", &domain(), &path.to_string_lossy()]).map_err(|e| e.to_string())?;
    if !ok {
        return Err(format!("launchctl bootstrap failed: {text}"));
    }
    Ok(path)
}

/// Stops the agent and removes its plist. The data stays (`solo wipe` removes it).
pub fn uninstall(label: &str) -> Result<Option<PathBuf>, String> {
    let path = plist_path(label).map_err(|e| e.to_string())?;
    let _ = launchctl(&["bootout", &format!("{}/{label}", domain())]);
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

    #[test]
    fn the_plist_keeps_the_daemon_alive_at_login() {
        let a = Agent {
            label: LABEL.into(),
            program: "/Users/a/Applications/Solo Dev.app/Contents/MacOS/solo".into(),
            args: vec!["daemon".into(), "--db".into(), "/tmp/x & <y>.db".into()],
            log: "/Users/a/Library/Logs/solo/daemon.log".into(),
        };
        let p = a.plist();
        assert!(p.contains("<key>Label</key>\n    <string>app.solo.dev</string>"));
        assert!(p.contains("<key>RunAtLoad</key>\n    <true/>"));
        assert!(p.contains("<key>KeepAlive</key>\n    <true/>"));
        assert!(
            p.contains("<string>/Users/a/Applications/Solo Dev.app/Contents/MacOS/solo</string>")
        );
        assert!(
            p.contains("<string>/tmp/x &amp; &lt;y&gt;.db</string>"),
            "escaped"
        );
        assert!(p.contains("<string>Aqua</string>"));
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
    fn app_bundle_paths() {
        assert!(inside_app_bundle(Path::new(
            "/Users/a/Applications/Solo Dev.app/Contents/MacOS/solo"
        )));
        assert!(!inside_app_bundle(Path::new(
            "/Users/a/solo/target/release/solo"
        )));
    }
}
