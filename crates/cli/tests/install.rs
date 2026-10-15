//! `install` while the daemon it replaces is running: the reinstall of 15 Oct failed with
//! "launchctl bootstrap failed: 5: Input/output error", because the old job was still being
//! torn down when the new one was loaded. Ignored by default: it loads a real LaunchAgent (under
//! a test label, on a scratch store with a dev key file) into this user's session, and removes it.
//!
//!     cargo test -p kudu-cli --test install -- --ignored
#![cfg(target_os = "macos")]

use kudu_brand::ACTIVE;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Install {
    label: String,
    dir: PathBuf,
}

impl Install {
    fn new() -> Install {
        let label = format!("{}.reinstall-test", ACTIVE.launchd_label());
        // Under target/: the scratch folder's path is too long for a Unix socket.
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ri{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Install { label, dir }
    }

    fn kudu(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kudu"))
            .arg("--db")
            .arg(self.dir.join(kudu_brand::DB_FILE))
            .arg("--dev-key-file")
            .arg(self.dir.join("dev.key"))
            .args(args)
            .output()
            .unwrap()
    }

    fn install(&self) -> String {
        let log = self.dir.join(kudu_brand::LOG_FILE);
        let out = self.kudu(&[
            "install",
            "--allow-unbundled",
            "--label",
            &self.label,
            "--log",
            log.to_str().unwrap(),
        ]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "install failed:\n{text}");
        text
    }

    fn pid(&self) -> u32 {
        let out = self.kudu(&["status", "--json"]);
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["pid"].as_u64().expect("a daemon answers") as u32
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = self.kudu(&["uninstall", "--label", &self.label]);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

#[test]
#[ignore = "loads a LaunchAgent into this user's session"]
fn installing_twice_in_a_row_replaces_the_running_daemon() {
    let t = Install::new();
    let first = t.install();
    assert!(first.contains("RECORDING: YES"), "{first}");
    let pid1 = t.pid();

    // At once, with that daemon running: it must stop (flushing), and the new one start. The
    // old daemon is paused for a second as the install begins, so it is still being torn down
    // when the new one could be loaded: the install must wait for it (on 15 Oct it didn't,
    // and launchd refused with "5: Input/output error").
    unsafe { libc::kill(pid1 as i32, libc::SIGSTOP) };
    let resume = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        unsafe { libc::kill(pid1 as i32, libc::SIGCONT) };
    });
    let second = t.install();
    resume.join().unwrap();
    assert!(
        second.contains("stopping the daemon that is running"),
        "{second}"
    );
    assert!(second.contains("RECORDING: YES"), "{second}");
    let pid2 = t.pid();
    assert_ne!(pid1, pid2, "a new daemon answers");
    assert!(!alive(pid1), "the old daemon is gone");

    // And a third time, to be sure the second left nothing half-done.
    let third = t.install();
    assert!(third.contains("RECORDING: YES"), "{third}");
    assert_ne!(t.pid(), pid2);

    // Each replaced daemon stopped cleanly (it flushed), not killed.
    let log = std::fs::read_to_string(t.dir.join(kudu_brand::LOG_FILE)).unwrap();
    assert!(
        log.matches("flushing and stopping").count() >= 2,
        "the old daemons stopped cleanly:\n{log}"
    );
    // The key check ran each time.
    assert!(second.contains("the daemon can read it without asking"));
}
