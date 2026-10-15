//! What watchers observe, and the trait they implement.
//!
//! A watcher (macOS in I2, Windows in I3, the browser extension in I4) turns OS state into
//! [`Signal`]s and pushes them into a [`Sink`]. It does no filtering of its own: the core
//! applies exclusions and redaction to every observation before anything is written, so a
//! watcher may report a password manager's window title and the core guarantees it never
//! lands. Watchers should still avoid reading what they don't need.
//!
//! This crate deliberately has no heavy dependencies and does not depend on `kudu-core`:
//! the fixture generator builds on it alone, so the answer keys cannot reach the core's
//! metric code.

use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// Wall-clock time in milliseconds since the Unix epoch, UTC.
pub type Ms = i64;

/// The kind of stream a bucket holds. One bucket exists per kind, watcher and host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BucketKind {
    /// The frontmost application.
    App,
    /// The focused window: title, document path, URL, edited and untitled flags.
    Window,
    /// Whether the user is active or idle.
    Afk,
    /// Lock, unlock, sleep, wake and clock jumps.
    System,
    /// The active tab of one browser, as reported by its extension.
    Browser,
    /// Reserved for calendar import; nothing writes it in I1.
    Calendar,
}

impl BucketKind {
    pub const ALL: [BucketKind; 6] = [
        BucketKind::App,
        BucketKind::Window,
        BucketKind::Afk,
        BucketKind::System,
        BucketKind::Browser,
        BucketKind::Calendar,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            BucketKind::App => "app",
            BucketKind::Window => "window",
            BucketKind::Afk => "afk",
            BucketKind::System => "system",
            BucketKind::Browser => "browser",
            BucketKind::Calendar => "calendar",
        }
    }

    pub fn parse(s: &str) -> Option<BucketKind> {
        BucketKind::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Identifies a bucket: one stream of one kind from one watcher on one host.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BucketRef {
    pub kind: BucketKind,
    /// The watcher's stable name, e.g. `mac-window` or `ext-chrome`.
    pub watcher: String,
    /// The host the watcher runs on.
    pub host: String,
    /// For browser buckets, the stable app id of the browser the extension lives in
    /// (`com.google.chrome`, `chrome.exe`). Browser time counts only while that app is
    /// frontmost. `None` for every other kind.
    pub app: Option<String>,
}

impl BucketRef {
    pub fn new(kind: BucketKind, watcher: impl Into<String>, host: impl Into<String>) -> Self {
        BucketRef {
            kind,
            watcher: watcher.into(),
            host: host.into(),
            app: None,
        }
    }

    pub fn browser(
        watcher: impl Into<String>,
        host: impl Into<String>,
        browser_app_id: impl Into<String>,
    ) -> Self {
        BucketRef {
            kind: BucketKind::Browser,
            watcher: watcher.into(),
            host: host.into(),
            app: Some(browser_app_id.into()),
        }
    }
}

/// The frontmost application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppObs {
    /// Stable id: the bundle id on macOS (`com.microsoft.VSCode`), the executable name on
    /// Windows (`Code.exe`). Never a display name.
    pub app_id: String,
    /// Display name, for people to read.
    pub app_name: String,
}

/// The focused window of the frontmost application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowObs {
    /// Stable id of the app that owns the window.
    pub app_id: String,
    pub title: String,
    /// The document's file path, when the OS exposes one.
    pub path: Option<String>,
    /// The document's URL, when the window shows one (browsers, web apps).
    pub url: Option<String>,
    /// The document has unsaved changes.
    pub edited: bool,
    /// The document has never been saved.
    pub untitled: bool,
    /// A private or incognito browsing window. Never stored.
    pub private: bool,
}

/// Whether the user is at the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfkObs {
    Active,
    Idle,
}

/// The active tab of a browser, from its extension.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserObs {
    pub url: String,
    pub title: String,
    /// The tab is in a private or incognito window. Never stored.
    pub private: bool,
    /// The extension found the page excluded and sent no URL or title (I4). Stored as excluded
    /// time; the core also applies its own rules to every URL it is given.
    #[serde(default)]
    pub excluded: bool,
}

/// One observation; its variant must match the bucket's kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Observation {
    App(AppObs),
    Window(WindowObs),
    Afk { status: AfkObs },
    Browser(BrowserObs),
}

impl Observation {
    pub fn kind(&self) -> BucketKind {
        match self {
            Observation::App(_) => BucketKind::App,
            Observation::Window(_) => BucketKind::Window,
            Observation::Afk { .. } => BucketKind::Afk,
            Observation::Browser(_) => BucketKind::Browser,
        }
    }
}

/// "At instant `ts`, this bucket's state was `obs`." Watchers send one whenever they look,
/// typically once a second, and immediately when something changes. The core merges
/// identical heartbeats into one event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub bucket: BucketRef,
    pub ts: Ms,
    pub obs: Observation,
}

/// A change in the machine's state, reported once when it happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SystemTransition {
    Lock,
    Unlock,
    Sleep,
    Wake,
    /// The wall clock moved by `delta_ms` relative to a monotonic clock (NTP step, manual
    /// change, VM resume). The watcher detects this; the core also detects backward jumps
    /// from heartbeat timestamps on its own.
    ClockJump {
        delta_ms: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemSignal {
    /// A bucket of kind [`BucketKind::System`].
    pub bucket: BucketRef,
    pub ts: Ms,
    pub transition: SystemTransition,
}

/// Everything a watcher can send.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "signal", rename_all = "snake_case")]
pub enum Signal {
    Heartbeat(Heartbeat),
    System(SystemSignal),
}

impl Signal {
    pub fn ts(&self) -> Ms {
        match self {
            Signal::Heartbeat(hb) => hb.ts,
            Signal::System(s) => s.ts,
        }
    }
}

/// Where a watcher pushes its signals. The daemon's sink queues them for the core's
/// recorder, which flushes about once a second.
pub trait Sink: Send + Sync {
    fn send(&self, signal: Signal);
}

/// A sink that keeps everything in memory, for watcher tests.
#[derive(Default)]
pub struct CollectSink {
    signals: Mutex<Vec<Signal>>,
}

impl CollectSink {
    pub fn new() -> Arc<Self> {
        Arc::new(CollectSink::default())
    }

    pub fn take(&self) -> Vec<Signal> {
        std::mem::take(&mut *self.signals.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Sink for CollectSink {
    fn send(&self, signal: Signal) {
        self.signals
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(signal);
    }
}

/// Whether the OS lets the watcher see what it needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    NotRequired,
    Granted,
    Denied,
    Unknown,
}

#[derive(Debug, thiserror::Error)]
pub enum WatcherError {
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("not supported on this platform: {0}")]
    Unsupported(String),
    #[error("watcher failed: {0}")]
    Failed(String),
}

/// An OS watcher. I2 implements it for macOS and I3 for Windows.
///
/// A watcher must never block on a dialog. If it lacks a permission it reports
/// [`Permission::Denied`] and sends nothing for the kinds that need it.
pub trait Watcher: Send {
    /// Stable name, used as [`BucketRef::watcher`].
    fn name(&self) -> &str;
    /// The bucket kinds this watcher produces.
    fn kinds(&self) -> &[BucketKind];
    fn permission(&self) -> Permission {
        Permission::NotRequired
    }
    /// Start observing and pushing signals into `sink`. Returns once the watcher is
    /// running; observation continues on the watcher's own thread or run loop.
    fn start(&mut self, sink: Arc<dyn Sink>) -> Result<(), WatcherError>;
    fn stop(&mut self) -> Result<(), WatcherError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names_round_trip() {
        for k in BucketKind::ALL {
            assert_eq!(BucketKind::parse(k.as_str()), Some(k));
        }
    }

    #[test]
    fn signals_round_trip_as_tagged_json() {
        let s = Signal::Heartbeat(Heartbeat {
            bucket: BucketRef::browser("ext", "h", "com.google.chrome"),
            ts: 5,
            obs: Observation::Browser(BrowserObs {
                url: "https://a.example/x".into(),
                title: "t".into(),
                private: false,
                excluded: false,
            }),
        });
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"signal\":\"heartbeat\""), "{json}");
        assert!(json.contains("\"type\":\"browser\""), "{json}");
        assert_eq!(serde_json::from_str::<Signal>(&json).unwrap(), s);
        let j = Signal::System(SystemSignal {
            bucket: BucketRef::new(BucketKind::System, "w", "h"),
            ts: 9,
            transition: SystemTransition::ClockJump {
                delta_ms: -3_600_000,
            },
        });
        let json = serde_json::to_string(&j).unwrap();
        assert_eq!(serde_json::from_str::<Signal>(&json).unwrap(), j);
    }
}
