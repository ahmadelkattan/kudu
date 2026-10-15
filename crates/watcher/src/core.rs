//! The watcher's state machine: OS events in, [`Signal`]s out. Every question to the OS goes
//! through the [`Os`] trait, so the whole design (what is read when, what is never read, what is
//! sent while locked) is unit-tested with a fake OS on any platform. The OS layers (the macOS
//! and Windows watchers) only turn notifications into calls on [`WatcherCore`].

use crate::afk::AfkTracker;
use crate::clock::ClockWatch;
use crate::doc::{self, DocStrings, WindowSnapshot};
use kudu_capture::{
    AfkObs, AppObs, BucketKind, BucketRef, Heartbeat, Ms, Observation, Signal, Sink, SystemSignal,
    SystemTransition, WindowObs,
};
use serde::Serialize;
use std::sync::Arc;

/// While the user is past the idle timeout, power assertions are listed every this many ticks
/// (and always on the look that would turn the user idle).
pub const ASSERTION_POLL_TICKS: u64 = 5;

/// Bucket watcher names (`BucketRef::watcher`) on macOS.
pub const WATCHER_APP: &str = "mac-app";
pub const WATCHER_WINDOW: &str = "mac-window";
pub const WATCHER_AFK: &str = "mac-afk";
pub const WATCHER_SYSTEM: &str = "mac-system";

/// The bucket watcher names one OS's watcher writes. They carry no product name, so a rename
/// never touches stored data (docs/BRAND.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatcherNames {
    pub app: &'static str,
    pub window: &'static str,
    pub afk: &'static str,
    pub system: &'static str,
}

impl WatcherNames {
    pub const MAC: WatcherNames = WatcherNames {
        app: WATCHER_APP,
        window: WATCHER_WINDOW,
        afk: WATCHER_AFK,
        system: WATCHER_SYSTEM,
    };
    pub const WINDOWS: WatcherNames = WatcherNames {
        app: "win-app",
        window: "win-window",
        afk: "win-afk",
        system: "win-system",
    };
}

/// Turns one focused window's shallow attributes into the observation sent: each OS has its
/// own rules for the document path and the edited and untitled flags.
pub type DescribeWindow = fn(&str, &WindowSnapshot, &DocStrings) -> WindowObs;

/// The frontmost application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppInfo {
    /// The bundle id on macOS, the executable's lowercased name on Windows (or the executable's
    /// name for a Mac app without a bundle id).
    pub app_id: String,
    pub name: String,
    pub pid: i32,
}

/// The outcome of reading the focused window of an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowRead {
    Window(WindowSnapshot),
    /// The app has no focused window (Finder's desktop, an app between windows).
    NoWindow,
    /// Accessibility is not granted (any more).
    NotAllowed,
    /// The app didn't answer in time, or answered with an error.
    Failed,
}

/// What the watcher asks the OS. The implementations live in the OS crates.
pub trait Os {
    /// Whether this process may read other apps' windows (macOS: the Accessibility grant;
    /// Windows needs none). Never prompts.
    fn ax_trusted(&mut self) -> bool;
    /// Shallow attributes of the app's focused window.
    fn read_window(&mut self, app: &AppInfo) -> WindowRead;
    /// Observe this app's focus and title changes (or stop observing, with `None`). Never
    /// called with a browser or an excluded app.
    fn watch(&mut self, app: Option<&AppInfo>);
    /// Seconds since the last keyboard, mouse or trackpad input, in this login session.
    fn seconds_since_input(&mut self) -> f64;
    /// Whether some process (not a keep-awake tool) stops the display sleeping: a call or a
    /// video.
    fn display_sleep_prevented(&mut self) -> bool;
    /// The screen's lock state from the session, if the OS says.
    fn screen_locked(&mut self) -> Option<bool>;
    /// The frontmost application.
    fn frontmost(&mut self) -> Option<AppInfo>;
}

/// Wall and monotonic time at one instant. The monotonic clock must count through sleep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    pub wall_ms: Ms,
    pub mono_ms: Ms,
}

/// Apps whose windows are never read: browsers (their pages land only through the extension)
/// and excluded apps. Given by the daemon, from the core's privacy policy.
pub type SkipWindow = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Clone)]
pub struct Config {
    pub host: String,
    pub idle_timeout_ms: Ms,
    /// Below the core's 5 s pulse.
    pub bridge_step_ms: Ms,
    /// Re-read the focused window every this many ticks even without a notification.
    pub window_poll_ticks: u64,
    /// Re-check the Accessibility grant every this many ticks.
    pub trust_poll_ticks: u64,
    /// Compare the lock state with the session every this many ticks (0: never).
    pub lock_poll_ticks: u64,
    pub clock_jump_ms: Ms,
    pub skip_window: SkipWindow,
    pub strings: DocStrings,
    /// The buckets' watcher names. Default: macOS's.
    pub names: WatcherNames,
    /// The OS's rules for a window's document, edited and untitled flags. Default: macOS's
    /// ([`doc::window_obs`]).
    pub describe_window: DescribeWindow,
    /// Called at the end of every tick, locked or not, with the wall time: the daemon's
    /// recorder runs its own once-a-second work on it, so the process has one timer.
    pub on_tick: Option<Arc<dyn Fn(Ms) + Send + Sync>>,
}

impl Config {
    pub fn new(host: impl Into<String>, skip_window: SkipWindow, strings: DocStrings) -> Config {
        Config {
            names: WatcherNames::MAC,
            describe_window: doc::window_obs,
            host: host.into(),
            idle_timeout_ms: 300_000,
            bridge_step_ms: 4_000,
            window_poll_ticks: 5,
            trust_poll_ticks: 30,
            lock_poll_ticks: 30,
            clock_jump_ms: 2_000,
            skip_window,
            strings,
            on_tick: None,
        }
    }
}

/// What the watcher reports about itself, for `kudu status`. No captured data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WatcherStatus {
    pub accessibility: bool,
    pub locked: bool,
    pub asleep: bool,
    pub idle: bool,
    pub ticks: u64,
    /// The longest time between two ticks, monotonic. A sleep is the usual longest gap.
    pub max_tick_gap_ms: Ms,
    /// Ticks more than 2 s after the previous one.
    pub late_ticks: u64,
    /// The longest time between two ticks with no sleep or wake between them: how late the
    /// timer ran while the machine was awake. Above the core's 5 s pulse, events split.
    pub max_awake_gap_ms: Ms,
    /// Of the late ticks, those with no sleep or wake between them.
    pub late_awake_ticks: u64,
    /// Sleep and wake notifications that changed the state.
    pub sleeps: u64,
    pub wakes: u64,
    /// A wake notification with no sleep before it: a sleep the watcher never heard of.
    pub wakes_without_sleep: u64,
    /// Sleeps ended by an unlock because the wake notification never came.
    pub wakes_at_unlock: u64,
    pub activations: u64,
    pub window_reads: u64,
    pub window_read_failures: u64,
    /// Activations of browsers and excluded apps, whose windows are never read.
    pub windows_not_read: u64,
    pub clock_jumps: u64,
}

pub struct WatcherCore {
    cfg: Config,
    sink: Arc<dyn Sink>,
    app_bucket: BucketRef,
    window_bucket: BucketRef,
    afk_bucket: BucketRef,
    system_bucket: BucketRef,
    app: Option<AppInfo>,
    /// The last window observation sent, re-sent each tick so its event extends.
    window: Option<WindowObs>,
    window_dirty: bool,
    screen_locked: bool,
    session_inactive: bool,
    asleep: bool,
    /// A sleep or wake notification came since the last tick, so the gap to the next tick is
    /// not the timer's lateness.
    slept_since_tick: bool,
    afk: AfkTracker,
    clock: ClockWatch,
    last_tick_mono: Option<Ms>,
    status: WatcherStatus,
}

impl WatcherCore {
    pub fn new(cfg: Config, sink: Arc<dyn Sink>, now: Now) -> WatcherCore {
        let host = cfg.host.clone();
        let n = cfg.names;
        WatcherCore {
            afk: AfkTracker::new(cfg.idle_timeout_ms, cfg.bridge_step_ms, now.wall_ms),
            clock: ClockWatch::new(cfg.clock_jump_ms),
            cfg,
            sink,
            app_bucket: BucketRef::new(BucketKind::App, n.app, host.clone()),
            window_bucket: BucketRef::new(BucketKind::Window, n.window, host.clone()),
            afk_bucket: BucketRef::new(BucketKind::Afk, n.afk, host.clone()),
            system_bucket: BucketRef::new(BucketKind::System, n.system, host),
            app: None,
            window: None,
            window_dirty: false,
            screen_locked: false,
            session_inactive: false,
            asleep: false,
            slept_since_tick: false,
            last_tick_mono: None,
            status: WatcherStatus::default(),
        }
    }

    pub fn status(&self) -> WatcherStatus {
        let mut s = self.status.clone();
        s.locked = self.locked();
        s.asleep = self.asleep;
        s.idle = self.afk.is_idle();
        s
    }

    fn locked(&self) -> bool {
        self.screen_locked || self.session_inactive
    }

    fn recording(&self) -> bool {
        !(self.locked() || self.asleep)
    }

    /// Reports the state at start: the lock state from the session (so a missed unlock can't
    /// stop recording), the Accessibility grant, the frontmost app and its window, and idle.
    pub fn start(&mut self, os: &mut dyn Os, now: Now) {
        self.status.accessibility = os.ax_trusted();
        self.clock.check(now.wall_ms, now.mono_ms);
        self.last_tick_mono = Some(now.mono_ms);
        if os.screen_locked() == Some(true) {
            self.set_locked(Some(true), None, now);
        }
        self.afk.reset(now.wall_ms);
        if let Some(app) = os.frontmost() {
            self.activated(os, now, app);
        }
        self.afk_tick(os, now);
    }

    /// The frontmost app changed (or was re-announced).
    pub fn activated(&mut self, os: &mut dyn Os, now: Now, app: AppInfo) {
        self.status.activations += 1;
        let changed = self.app.as_ref() != Some(&app);
        self.app = Some(app);
        if !self.recording() {
            return;
        }
        self.send_app(now);
        if changed {
            self.watch_current(os);
        }
        self.refresh_window(os, now);
    }

    /// An Accessibility notification: the focused window or its title changed. The window is
    /// read again on the next tick, so a burst of notifications costs one read.
    pub fn window_changed(&mut self) {
        self.window_dirty = true;
    }

    /// About once a second.
    pub fn tick(&mut self, os: &mut dyn Os, now: Now) {
        self.tick_inner(os, now);
        if let Some(f) = &self.cfg.on_tick {
            f(now.wall_ms);
        }
    }

    fn tick_inner(&mut self, os: &mut dyn Os, now: Now) {
        self.status.ticks += 1;
        if let Some(prev) = self.last_tick_mono.replace(now.mono_ms) {
            let gap = now.mono_ms - prev;
            let awake = !(self.asleep || self.slept_since_tick);
            self.status.max_tick_gap_ms = self.status.max_tick_gap_ms.max(gap);
            if awake {
                self.status.max_awake_gap_ms = self.status.max_awake_gap_ms.max(gap);
            }
            if gap > 2_000 {
                self.status.late_ticks += 1;
                if awake {
                    self.status.late_awake_ticks += 1;
                }
            }
        }
        self.slept_since_tick = false;
        if let Some(delta_ms) = self.clock.check(now.wall_ms, now.mono_ms) {
            self.status.clock_jumps += 1;
            self.send_system(now.wall_ms, SystemTransition::ClockJump { delta_ms });
        }
        let n = self.status.ticks;
        if self.cfg.lock_poll_ticks > 0 && n.is_multiple_of(self.cfg.lock_poll_ticks) {
            // A missed notification can't stop recording, or keep recording a locked screen.
            if let Some(locked) = os.screen_locked() {
                let was = self.locked();
                self.set_locked(Some(locked), None, now);
                if was && self.recording() {
                    self.resume(os, now, false);
                    return;
                }
            }
        }
        if n.is_multiple_of(self.cfg.trust_poll_ticks) {
            let trusted = os.ax_trusted();
            if trusted != self.status.accessibility {
                self.status.accessibility = trusted;
                if trusted {
                    self.watch_current(os);
                    self.window_dirty = true;
                } else {
                    os.watch(None);
                    self.window = None;
                }
            }
        }
        if !self.recording() {
            return;
        }
        if self.app.is_some() {
            self.send_app(now);
        }
        if self.window_dirty || n.is_multiple_of(self.cfg.window_poll_ticks) {
            self.refresh_window(os, now);
        } else if let Some(w) = self.window.clone() {
            self.send_window(now, w);
        }
        self.afk_tick(os, now);
    }

    pub fn lock(&mut self, os: &mut dyn Os, now: Now) {
        let _ = os;
        self.set_locked(Some(true), None, now);
    }

    pub fn unlock(&mut self, os: &mut dyn Os, now: Now) {
        let was = !self.recording();
        self.end_sleep_at_unlock(now);
        self.set_locked(Some(false), None, now);
        if was && self.recording() {
            self.resume(os, now, true);
        }
    }

    /// Fast user switching: another user took the console (`active = false`) or gave it back.
    pub fn session_active(&mut self, os: &mut dyn Os, now: Now, active: bool) {
        let was = self.locked();
        self.set_locked(None, Some(!active), now);
        if was && self.recording() {
            self.resume(os, now, true);
        }
    }

    /// The system is going to sleep. On a Mac whose lid closes this comes first, about a
    /// second before the screen locks, and the timer keeps ticking until the machine really
    /// sleeps (half a minute on the 14 Oct day, docs/MACOS_SIGNALS.md).
    pub fn sleep(&mut self, now: Now) {
        self.slept_since_tick = true;
        if !self.asleep {
            self.asleep = true;
            self.status.sleeps += 1;
            self.send_system(now.wall_ms, SystemTransition::Sleep);
        }
    }

    /// The system woke. Recording resumes only if the screen isn't locked: after a lid close
    /// the unlock comes later, and resumes it.
    pub fn wake(&mut self, os: &mut dyn Os, now: Now) {
        self.slept_since_tick = true;
        if !self.asleep {
            self.status.wakes_without_sleep += 1;
            return;
        }
        self.asleep = false;
        self.status.wakes += 1;
        self.send_system(now.wall_ms, SystemTransition::Wake);
        if self.recording() {
            self.resume(os, now, false);
        }
    }

    /// Nobody unlocks a sleeping machine: an unlock notification while asleep means the wake
    /// notification was missed, and the sleep ends here, so a missed wake can't stop recording
    /// past the next unlock. Only the notification counts: the session poll may still read
    /// "unlocked" in the second before a lid-close lock lands, while the machine goes to sleep.
    fn end_sleep_at_unlock(&mut self, now: Now) {
        if self.asleep {
            self.asleep = false;
            self.slept_since_tick = true;
            self.status.wakes_at_unlock += 1;
            self.send_system(now.wall_ms, SystemTransition::Wake);
        }
    }

    /// Lock and unlock as seen from either source; one transition per change of the combined
    /// state.
    fn set_locked(&mut self, screen: Option<bool>, session: Option<bool>, now: Now) {
        let before = self.locked();
        if let Some(s) = screen {
            self.screen_locked = s;
        }
        if let Some(s) = session {
            self.session_inactive = s;
        }
        match (before, self.locked()) {
            (false, true) => self.send_system(now.wall_ms, SystemTransition::Lock),
            (true, false) => self.send_system(now.wall_ms, SystemTransition::Unlock),
            _ => {}
        }
    }

    /// After an unlock or wake the core has closed every event: report the current app, window
    /// and idle state at once.
    fn resume(&mut self, os: &mut dyn Os, now: Now, user_activity: bool) {
        self.afk.reset(now.wall_ms);
        if user_activity {
            self.afk.note_activity(now.wall_ms);
        }
        self.window = None;
        let app = os.frontmost().or_else(|| self.app.clone());
        self.app = None;
        if let Some(app) = app {
            self.activated(os, now, app);
        }
        self.afk_tick(os, now);
    }

    fn watch_current(&mut self, os: &mut dyn Os) {
        match &self.app {
            Some(app) if self.status.accessibility && !(self.cfg.skip_window)(&app.app_id) => {
                os.watch(Some(app))
            }
            _ => os.watch(None),
        }
    }

    fn refresh_window(&mut self, os: &mut dyn Os, now: Now) {
        self.window_dirty = false;
        let Some(app) = self.app.clone() else {
            return;
        };
        if !self.status.accessibility {
            // Without the grant only app, idle, lock and sleep are recorded.
            self.window = None;
            return;
        }
        let obs = if (self.cfg.skip_window)(&app.app_id) {
            // Never read: a browser's title can't be checked against the domain rules, and an
            // excluded app's title has no business being read at all.
            self.status.windows_not_read += 1;
            doc::blank_window(&app.app_id)
        } else {
            self.status.window_reads += 1;
            match os.read_window(&app) {
                WindowRead::Window(snap) => {
                    (self.cfg.describe_window)(&app.app_id, &snap, &self.cfg.strings)
                }
                WindowRead::NoWindow => doc::blank_window(&app.app_id),
                WindowRead::NotAllowed => {
                    self.status.accessibility = false;
                    os.watch(None);
                    self.window = None;
                    return;
                }
                WindowRead::Failed => {
                    self.status.window_read_failures += 1;
                    match &self.window {
                        Some(w) if w.app_id == app.app_id => w.clone(),
                        _ => doc::blank_window(&app.app_id),
                    }
                }
            }
        };
        self.send_window(now, obs);
    }

    fn afk_tick(&mut self, os: &mut dyn Os, now: Now) {
        if !self.recording() {
            return;
        }
        let secs = os.seconds_since_input();
        // Listing power assertions is an IPC to powerd (about 0.2 ms): ask only past the
        // timeout, always on the look that would turn the user idle (so a video is never taken
        // for idle), and otherwise every 5th tick.
        let ask = self.afk.past_timeout(secs)
            && (self.afk.would_turn_idle(now.wall_ms, secs)
                || self.status.ticks.is_multiple_of(ASSERTION_POLL_TICKS));
        let held = ask && os.display_sleep_prevented();
        for (ts, idle) in self.afk.update(now.wall_ms, secs, held) {
            self.sink.send(Signal::Heartbeat(Heartbeat {
                bucket: self.afk_bucket.clone(),
                ts,
                obs: Observation::Afk {
                    status: if idle { AfkObs::Idle } else { AfkObs::Active },
                },
            }));
        }
    }

    fn send_app(&mut self, now: Now) {
        let Some(app) = &self.app else { return };
        self.sink.send(Signal::Heartbeat(Heartbeat {
            bucket: self.app_bucket.clone(),
            ts: now.wall_ms,
            obs: Observation::App(AppObs {
                app_id: app.app_id.clone(),
                app_name: app.name.clone(),
            }),
        }));
    }

    fn send_window(&mut self, now: Now, obs: WindowObs) {
        self.sink.send(Signal::Heartbeat(Heartbeat {
            bucket: self.window_bucket.clone(),
            ts: now.wall_ms,
            obs: Observation::Window(obs.clone()),
        }));
        self.window = Some(obs);
    }

    fn send_system(&mut self, ts: Ms, transition: SystemTransition) {
        self.sink.send(Signal::System(SystemSignal {
            bucket: self.system_bucket.clone(),
            ts,
            transition,
        }));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kudu_capture::CollectSink;
    use std::collections::HashMap;

    /// A scripted OS: answers from fields, and counts what was asked.
    #[derive(Default)]
    pub struct FakeOs {
        pub trusted: bool,
        pub front: Option<AppInfo>,
        pub windows: HashMap<i32, WindowRead>,
        pub idle_secs: f64,
        pub assertion: bool,
        pub locked: Option<bool>,
        pub reads: Vec<String>,
        pub watched: Vec<Option<String>>,
        pub assertion_queries: u64,
    }

    impl Os for FakeOs {
        fn ax_trusted(&mut self) -> bool {
            self.trusted
        }
        fn read_window(&mut self, app: &AppInfo) -> WindowRead {
            self.reads.push(app.app_id.clone());
            if !self.trusted {
                return WindowRead::NotAllowed;
            }
            self.windows
                .get(&app.pid)
                .cloned()
                .unwrap_or(WindowRead::NoWindow)
        }
        fn watch(&mut self, app: Option<&AppInfo>) {
            self.watched.push(app.map(|a| a.app_id.clone()));
        }
        fn seconds_since_input(&mut self) -> f64 {
            self.idle_secs
        }
        fn display_sleep_prevented(&mut self) -> bool {
            self.assertion_queries += 1;
            self.assertion
        }
        fn screen_locked(&mut self) -> Option<bool> {
            self.locked
        }
        fn frontmost(&mut self) -> Option<AppInfo> {
            self.front.clone()
        }
    }

    pub fn app(id: &str, pid: i32) -> AppInfo {
        AppInfo {
            app_id: id.into(),
            name: id.rsplit('.').next().unwrap().into(),
            pid,
        }
    }

    pub fn window(title: &str, doc: Option<&str>, edited: bool) -> WindowRead {
        WindowRead::Window(WindowSnapshot {
            title: Some(title.into()),
            document: doc.map(Into::into),
            close_button_edited: Some(edited),
            ..Default::default()
        })
    }

    fn skip_browsers() -> SkipWindow {
        Arc::new(|id: &str| {
            let id = id.to_ascii_lowercase();
            id == "com.apple.safari"
                || id == "com.google.chrome"
                || id == "com.apple.keychainaccess"
        })
    }

    pub fn core(sink: &Arc<CollectSink>, t: Ms) -> WatcherCore {
        let cfg = Config::new("h", skip_browsers(), DocStrings::english());
        WatcherCore::new(cfg, sink.clone(), at(t))
    }

    pub fn at(t: Ms) -> Now {
        Now {
            wall_ms: t,
            mono_ms: t,
        }
    }

    fn kinds(signals: &[Signal]) -> Vec<String> {
        signals
            .iter()
            .map(|s| match s {
                Signal::Heartbeat(h) => match &h.obs {
                    Observation::App(a) => format!("app {}", a.app_id),
                    Observation::Window(w) => format!(
                        "window {} {:?}{}{}",
                        w.app_id,
                        w.title,
                        if w.edited { " edited" } else { "" },
                        if w.untitled { " untitled" } else { "" }
                    ),
                    Observation::Afk { status } => format!("afk {status:?} @{}", h.ts),
                    Observation::Browser(_) => "browser".into(),
                },
                Signal::System(s) => format!("system {:?} @{}", s.transition, s.ts),
            })
            .collect()
    }

    #[test]
    fn start_reports_app_window_and_idle() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            ..Default::default()
        };
        os.windows.insert(10, window("Untitled", None, true));
        let mut c = core(&sink, 1_000);
        c.start(&mut os, at(1_000));
        assert_eq!(
            kinds(&sink.take()),
            [
                "app com.apple.TextEdit",
                "window com.apple.TextEdit \"Untitled\" edited untitled",
                "afk Active @1000",
            ]
        );
        assert_eq!(os.watched, [Some("com.apple.TextEdit".to_string())]);
        assert_eq!(
            os.assertion_queries, 0,
            "no assertion query while input is recent"
        );
    }

    #[test]
    fn a_locked_screen_at_start_is_reported_and_nothing_else_is_sent() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            locked: Some(true),
            ..Default::default()
        };
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        assert_eq!(kinds(&sink.take()), ["system Lock @0"]);
        for s in 1..=10 {
            c.tick(&mut os, at(s * 1000));
        }
        assert!(sink.take().is_empty(), "nothing while locked");
        assert!(os.reads.is_empty(), "no window is read while locked");
        // A missed unlock is caught from the session within lock_poll_ticks.
        os.locked = Some(false);
        for s in 11..=30 {
            c.tick(&mut os, at(s * 1000));
        }
        let k = kinds(&sink.take());
        assert_eq!(k[0], "system Unlock @30000");
        assert!(k.contains(&"app com.apple.TextEdit".to_string()), "{k:?}");
    }

    #[test]
    fn browsers_and_excluded_apps_are_never_read() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            ..Default::default()
        };
        os.windows.insert(
            20,
            window("PLANTED bank statement", Some("file:///x"), false),
        );
        os.windows
            .insert(30, window("PLANTED keychain", None, false));
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        os.reads.clear();
        c.activated(&mut os, at(1000), app("com.google.Chrome", 20));
        for s in 2..=12 {
            c.window_changed();
            c.tick(&mut os, at(s * 1000));
        }
        c.activated(&mut os, at(13_000), app("com.apple.keychainaccess", 30));
        c.tick(&mut os, at(14_000));
        assert!(os.reads.is_empty(), "read {:?}", os.reads);
        assert_eq!(
            os.watched.last(),
            Some(&None),
            "no observer on a browser or an excluded app"
        );
        let k = kinds(&sink.take());
        assert!(
            k.contains(&"window com.google.Chrome \"\"".to_string()),
            "{k:?}"
        );
        assert!(k.contains(&"window com.apple.keychainaccess \"\"".to_string()));
        assert!(k.iter().all(|s| !s.contains("PLANTED")));
        assert_eq!(c.status().windows_not_read, 13);
    }

    #[test]
    fn without_accessibility_only_app_idle_lock_and_sleep_are_sent() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: false,
            front: Some(app("com.apple.TextEdit", 10)),
            ..Default::default()
        };
        os.windows.insert(10, window("secret.txt", None, false));
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        for s in 1..=10 {
            c.tick(&mut os, at(s * 1000));
        }
        let k = kinds(&sink.take());
        assert!(k.iter().all(|s| !s.starts_with("window")), "{k:?}");
        assert!(k.iter().any(|s| s.starts_with("afk")));
        assert!(os.reads.is_empty());
        assert!(!c.status().accessibility);
        // The grant arrives: windows start within trust_poll_ticks, without a restart.
        os.trusted = true;
        for s in 11..=30 {
            c.tick(&mut os, at(s * 1000));
        }
        let k = kinds(&sink.take());
        assert!(
            k.contains(&"window com.apple.TextEdit \"secret.txt\"".to_string()),
            "{k:?}"
        );
        assert!(c.status().accessibility);
    }

    #[test]
    fn the_window_is_polled_slowly_and_read_at_once_after_a_notification() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            ..Default::default()
        };
        os.windows
            .insert(10, window("a.txt", Some("file:///tmp/a.txt"), false));
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        os.reads.clear();
        for s in 1..=10 {
            c.tick(&mut os, at(s * 1000));
        }
        assert_eq!(os.reads.len(), 2, "every 5 ticks: {:?}", os.reads);
        os.windows
            .insert(10, window("a.txt", Some("file:///tmp/a.txt"), true));
        c.window_changed();
        c.tick(&mut os, at(11_000));
        assert_eq!(os.reads.len(), 3);
        let k = kinds(&sink.take());
        assert!(k.contains(&"window com.apple.TextEdit \"a.txt\" edited".to_string()));
        // Between reads the last observation is re-sent, so the event extends.
        let windows = k.iter().filter(|s| s.starts_with("window")).count();
        assert_eq!(windows, 11);
    }

    #[test]
    fn a_failed_read_keeps_the_last_window_of_the_same_app() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            ..Default::default()
        };
        os.windows.insert(10, window("a.txt", None, false));
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        os.windows.insert(10, WindowRead::Failed);
        c.window_changed();
        c.tick(&mut os, at(1000));
        let k = kinds(&sink.take());
        assert!(
            k.contains(&"window com.apple.TextEdit \"a.txt\"".to_string()),
            "{k:?}"
        );
        assert_eq!(c.status().window_read_failures, 1);
    }

    #[test]
    fn lock_unlock_sleep_wake() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            ..Default::default()
        };
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        c.lock(&mut os, at(1000));
        c.lock(&mut os, at(1500));
        c.tick(&mut os, at(2000));
        c.unlock(&mut os, at(3000));
        let k = kinds(&sink.take());
        assert_eq!(k[0], "system Lock @1000");
        assert_eq!(
            k[1], "system Unlock @3000",
            "one Lock, nothing while locked: {k:?}"
        );
        assert!(k[2..].contains(&"app com.apple.TextEdit".to_string()));
        assert!(k[2..].contains(&"afk Active @3000".to_string()), "{k:?}");
        c.sleep(at(4000));
        c.tick(&mut os, at(5000));
        os.front = Some(app("com.apple.Preview", 11));
        c.wake(&mut os, at(9000));
        let k = kinds(&sink.take());
        assert_eq!(k[0], "system Sleep @4000");
        assert_eq!(k[1], "system Wake @9000");
        assert!(
            k.contains(&"app com.apple.Preview".to_string()),
            "re-read at wake: {k:?}"
        );
        // Fast user switching locks too, and the two sources combine into one state.
        c.session_active(&mut os, at(10_000), false);
        c.lock(&mut os, at(10_500));
        c.unlock(&mut os, at(11_000));
        c.session_active(&mut os, at(12_000), true);
        let k: Vec<String> = kinds(&sink.take())
            .into_iter()
            .filter(|s| s.starts_with("system"))
            .collect();
        assert_eq!(k, ["system Lock @10000", "system Unlock @12000"]);
    }

    /// One tick a second over `[from, to]` (whole seconds), as the timer does while it runs.
    fn ticks(c: &mut WatcherCore, os: &mut FakeOs, from: Ms, to: Ms) {
        let mut t = from;
        while t <= to {
            c.tick(os, at(t));
            t += 1000;
        }
    }

    /// The real order and timing of the 14 Oct lid close (docs/MACOS_SIGNALS.md), relative to
    /// its last active second: the sleep notification 2.9 s in, the lock 1.5 s after it, the
    /// timer ticking on for half a minute until the machine really slept, a 2 h 14 m gap, ticks
    /// again 4 s before the wake notification, and the unlock 14.3 s after that.
    #[test]
    fn the_real_lid_close_sleep_then_lock_then_wake_then_unlock() {
        const GAP: Ms = 8_045_737; // the watcher's longest gap that night
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.anthropic.claudefordesktop", 10)),
            locked: Some(false),
            ..Default::default()
        };
        os.windows.insert(10, window("Claude", None, false));
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        ticks(&mut c, &mut os, 1_000, 2_000);
        sink.take();

        c.sleep(at(2_880));
        os.locked = Some(true);
        c.lock(&mut os, at(4_408));
        ticks(&mut c, &mut os, 3_000, 34_000); // until the machine really sleeps
        let resumed = 34_000 + GAP;
        ticks(&mut c, &mut os, resumed, resumed + 3_000); // before the wake notification
        let woke = resumed + 3_716;
        c.wake(&mut os, at(woke));
        ticks(&mut c, &mut os, resumed + 4_000, resumed + 17_000); // the lock screen
        let unlocked = woke + 14_345;
        os.locked = Some(false);
        c.unlock(&mut os, at(unlocked));

        let k = kinds(&sink.take());
        assert_eq!(
            k[..4],
            [
                "system Sleep @2880".to_string(),
                "system Lock @4408".to_string(),
                format!("system Wake @{woke}"),
                format!("system Unlock @{unlocked}"),
            ],
            "nothing between the sleep and the unlock: {k:?}"
        );
        assert!(
            k[4..].contains(&"app com.anthropic.claudefordesktop".to_string()),
            "recording resumes at the unlock: {k:?}"
        );
        assert!(k[4..].contains(&format!("afk Active @{unlocked}")), "{k:?}");
        assert_eq!(os.reads.len(), 2, "no window read while asleep or locked");
        let st = c.status();
        assert_eq!(st.max_tick_gap_ms, GAP);
        assert_eq!(
            st.max_awake_gap_ms, 1_000,
            "the gap is the sleep's, not the timer's"
        );
        assert_eq!((st.late_ticks, st.late_awake_ticks), (1, 0));
        assert_eq!((st.sleeps, st.wakes, st.wakes_without_sleep), (1, 1, 0));
        assert!(!st.asleep && !st.locked);
    }

    /// The order the brief expected (the screen locks first, the display sleeps, then the
    /// system): Apple menu → Sleep on a locked Mac, or idle sleep after the screen locked.
    /// The wake must not resume recording on a locked screen.
    #[test]
    fn locked_then_asleep_then_awake_then_unlocked() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            locked: Some(false),
            ..Default::default()
        };
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        os.locked = Some(true);
        c.lock(&mut os, at(1_000));
        ticks(&mut c, &mut os, 1_000, 600_000); // the display sleeps: no signal of its own
        c.sleep(at(600_500));
        ticks(&mut c, &mut os, 601_000, 610_000);
        ticks(&mut c, &mut os, 4_000_000, 4_000_060); // woken, the session polled twice
        c.wake(&mut os, at(4_000_100));
        ticks(&mut c, &mut os, 4_001_000, 4_030_000);
        assert_eq!(
            kinds(&sink.take()),
            [
                "system Lock @1000",
                "system Sleep @600500",
                "system Wake @4000100"
            ],
            "still locked after the wake: nothing recorded"
        );
        os.locked = Some(false);
        c.unlock(&mut os, at(4_031_000));
        let k = kinds(&sink.take());
        assert_eq!(k[0], "system Unlock @4031000");
        assert!(k.contains(&"app com.apple.TextEdit".to_string()), "{k:?}");
        let st = c.status();
        assert_eq!(st.max_awake_gap_ms, 1_000);
        assert_eq!((st.sleeps, st.wakes), (1, 1));
    }

    /// A dark wake (Power Nap, maintenance) runs the timer but posts no wake notification and
    /// has nobody at the screen: nothing is recorded, and the sleep goes on.
    #[test]
    fn a_dark_wake_records_nothing() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            locked: Some(false),
            ..Default::default()
        };
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        os.reads.clear();
        c.sleep(at(1_000));
        os.locked = Some(true);
        c.lock(&mut os, at(2_000));
        os.idle_secs = 3_600.0;
        ticks(&mut c, &mut os, 3_600_000, 3_660_000);
        assert_eq!(
            kinds(&sink.take()),
            ["system Sleep @1000", "system Lock @2000"]
        );
        assert!(c.status().asleep);
        assert!(os.reads.is_empty());
    }

    /// A wake notification that never comes can't stop recording past the next unlock (nobody
    /// unlocks a sleeping Mac). A wake with no sleep before it is counted, for `kudu status`.
    #[test]
    fn a_missed_wake_ends_at_the_unlock() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            trusted: true,
            front: Some(app("com.apple.TextEdit", 10)),
            locked: Some(false),
            ..Default::default()
        };
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        c.sleep(at(1_000));
        os.locked = Some(true);
        c.lock(&mut os, at(2_000));
        // The session poll during the sleep reads "unlocked" (the race before a lock lands):
        // that alone doesn't end the sleep, though it ends the lock.
        os.locked = Some(false);
        ticks(&mut c, &mut os, 3_000, 33_000);
        assert!(c.status().asleep, "a poll doesn't end a sleep");
        assert!(sink
            .take()
            .iter()
            .all(|s| !matches!(s, Signal::Heartbeat(_))));
        ticks(&mut c, &mut os, 9_000_000, 9_000_030);
        c.unlock(&mut os, at(9_000_500));
        let k = kinds(&sink.take());
        assert_eq!(k[0], "system Wake @9000500", "{k:?}");
        assert!(k.contains(&"app com.apple.TextEdit".to_string()), "{k:?}");
        let st = c.status();
        assert_eq!((st.wakes, st.wakes_at_unlock), (0, 1));
        // The late notification changes nothing, and is counted.
        c.wake(&mut os, at(9_001_000));
        assert!(kinds(&sink.take()).iter().all(|s| !s.starts_with("system")));
        assert_eq!(c.status().wakes_without_sleep, 1);
    }

    #[test]
    fn clock_jumps_are_reported() {
        let sink = CollectSink::new();
        let mut os = FakeOs::default();
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        sink.take();
        c.tick(
            &mut os,
            Now {
                wall_ms: 1000 - 3_600_000,
                mono_ms: 1000,
            },
        );
        let k = kinds(&sink.take());
        assert_eq!(
            k[0],
            format!(
                "system ClockJump {{ delta_ms: -3600000 }} @{}",
                1000 - 3_600_000
            )
        );
    }

    #[test]
    fn idle_asks_about_assertions_only_past_the_timeout() {
        let sink = CollectSink::new();
        let mut os = FakeOs {
            front: Some(app("com.apple.TextEdit", 10)),
            ..Default::default()
        };
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        for s in 1..=299 {
            os.idle_secs = s as f64;
            c.tick(&mut os, at(s * 1000));
        }
        assert_eq!(os.assertion_queries, 0);
        os.assertion = true;
        os.idle_secs = 400.0;
        c.tick(&mut os, at(400_000));
        assert_eq!(os.assertion_queries, 1);
        assert!(!c.status().idle, "a video keeps the user active");
        os.assertion = false;
        os.idle_secs = 1000.0;
        c.tick(&mut os, at(1_000_000));
        assert!(c.status().idle);
        // While idle, the list is asked for only every 5th tick.
        let before = os.assertion_queries;
        for s in 1..=20 {
            os.idle_secs = 1000.0 + s as f64;
            c.tick(&mut os, at(1_000_000 + s * 1000));
        }
        assert_eq!(
            os.assertion_queries - before,
            4,
            "every 5th tick while idle"
        );
        assert!(c.status().idle);
    }

    #[test]
    fn a_video_found_late_never_leaves_an_idle_gap() {
        // A video starts with the last input; the assertion is checked on the look that would
        // turn the user idle, so the user stays active throughout, even though most ticks
        // don't ask.
        let sink = CollectSink::new();
        let mut os = FakeOs {
            front: Some(app("com.apple.TextEdit", 10)),
            assertion: true,
            idle_secs: 2.0,
            ..Default::default()
        };
        let mut c = core(&sink, 0);
        c.start(&mut os, at(0));
        for s in 1..=900 {
            // The last input came 2 s before the start, so the timeout falls on tick 298: not
            // a 5th tick, which only the look-that-would-turn-idle check covers.
            os.idle_secs = s as f64 + 2.0;
            c.tick(&mut os, at(s * 1000));
            assert!(!c.status().idle, "idle at {s} s while a video plays");
        }
        let idle_beats = sink
            .take()
            .into_iter()
            .filter(|s| matches!(s, Signal::Heartbeat(h) if h.obs == Observation::Afk { status: AfkObs::Idle }))
            .count();
        assert_eq!(idle_beats, 0);
        assert!(
            os.assertion_queries < 900 / 4,
            "{} queries",
            os.assertion_queries
        );
    }
}
