//! Windows capture: the foreground app, its window's caption, Office's document through COM,
//! idle, lock, sleep and clock jumps, as [`kudu_capture::Signal`]s.
//!
//! The design is the shared one (`kudu-watcher`, the same state machine as macOS, tested with
//! a fake OS). What is Windows-specific and pure is here and tested on any OS:
//! [`doc`] (the document, edited and untitled rules per app) and [`power`] (suspend and the
//! display combined into one asleep state). The Win32 layer ([`win`], Windows only) turns
//! window-event hooks, session and power notifications and a 1 s timer into calls on the
//! shared core, on one thread with a message-only window.
//!
//! It is gentle with other apps: no DLL in any process (out-of-context event hooks), no
//! keyboard or mouse hook, no UI Automation or MSAA on any window (titles come from
//! `GetWindowTextW`), and never a browser's or an excluded app's caption.

pub mod doc;
pub mod power;
#[cfg(windows)]
pub mod win;

use kudu_watcher::core::{Config, WatcherNames};

/// The shared watcher's configuration for Windows: the `win-*` bucket names and the Windows
/// document rules ([`doc::window_obs`]). With `test_notifications` the lock state isn't
/// reconciled with the session, so a lock a test posts stays until it posts the unlock.
pub fn windows_config(mut cfg: Config, test_notifications: bool) -> Config {
    cfg.names = WatcherNames::WINDOWS;
    cfg.describe_window = doc::window_obs;
    if test_notifications {
        cfg.lock_poll_ticks = 0;
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;
    use kudu_capture::{BucketKind, CollectSink, Observation, Signal};
    use kudu_watcher::core::{AppInfo, Now, Os, WatcherCore, WindowRead};
    use kudu_watcher::doc::{DocStrings, WindowSnapshot};
    use std::sync::Arc;

    /// One foreground app with one window; nothing else.
    struct OneWindow(WindowRead);

    impl Os for OneWindow {
        fn ax_trusted(&mut self) -> bool {
            true
        }
        fn read_window(&mut self, _app: &AppInfo) -> WindowRead {
            self.0.clone()
        }
        fn watch(&mut self, _app: Option<&AppInfo>) {}
        fn seconds_since_input(&mut self) -> f64 {
            0.0
        }
        fn display_sleep_prevented(&mut self) -> bool {
            false
        }
        fn screen_locked(&mut self) -> Option<bool> {
            Some(false)
        }
        fn frontmost(&mut self) -> Option<AppInfo> {
            Some(AppInfo {
                app_id: "notepad.exe".into(),
                name: "Notepad".into(),
                pid: 7,
            })
        }
    }

    #[test]
    fn the_windows_watcher_writes_win_buckets_with_the_windows_rules() {
        let sink = CollectSink::new();
        let cfg = windows_config(
            Config::new("h", Arc::new(|_: &str| false), DocStrings::english()),
            false,
        );
        assert_eq!(
            cfg.lock_poll_ticks, 30,
            "the lock state is reconciled outside tests"
        );
        let now = Now {
            wall_ms: 1_000,
            mono_ms: 1_000,
        };
        let mut core = WatcherCore::new(cfg, sink.clone(), now);
        let mut os = OneWindow(WindowRead::Window(WindowSnapshot {
            title: Some("*Untitled - Notepad".into()),
            ..Default::default()
        }));
        core.start(&mut os, now);
        let signals = sink.take();
        let mut kinds = Vec::new();
        for s in &signals {
            if let Signal::Heartbeat(h) = s {
                assert!(h.bucket.watcher.starts_with("win-"), "{}", h.bucket.watcher);
                kinds.push(h.bucket.kind);
                if let Observation::Window(w) = &h.obs {
                    // Notepad's star: only the Windows rules read it.
                    assert!(w.edited && w.untitled, "{w:?}");
                }
            }
        }
        assert!(kinds.contains(&BucketKind::App) && kinds.contains(&BucketKind::Window));
        let test = windows_config(
            Config::new("h", Arc::new(|_: &str| false), DocStrings::english()),
            true,
        );
        assert_eq!(test.lock_poll_ticks, 0, "a posted lock stays in tests");
    }
}
