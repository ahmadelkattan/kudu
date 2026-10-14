//! The local socket's protocol: one JSON object per line each way. A request is answered by one
//! [`Response`] line, except `probe`, which streams [`ProbeEvent`] lines until the client hangs
//! up. Everything that crosses the socket has been through the core's privacy rules.

use kudu_core::model::EventData;
use kudu_core::recorder::PauseState;
use kudu_core::Ms;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Stream events as they are recorded. `all` also streams heartbeats that only extended an
    /// event.
    Probe {
        #[serde(default)]
        all: bool,
    },
    Pause {
        #[serde(default)]
        minutes: Option<u64>,
    },
    Resume,
    Delete {
        from_ms: Ms,
        to_ms: Ms,
    },
    Flush,
    /// Every metric for `[from_ms, to_ms)`, in the OS's local time zone.
    Metrics {
        from_ms: Ms,
        to_ms: Ms,
        #[serde(default)]
        host: Option<String>,
    },
    Timeline {
        from_ms: Ms,
        to_ms: Ms,
        #[serde(default)]
        host: Option<String>,
    },
    Export,
    /// The user's exclusions, replaced as a whole.
    Exclude {
        apps: Vec<String>,
        domains: Vec<String>,
    },
    Retention {
        days: Option<u32>,
    },
    Prune,
    /// The store's settings the CLI shows: exclusions, retention, pause.
    Settings,
    /// Delete the database and its key, then start an empty store with a new key.
    Wipe,
    /// Flush and stop the daemon (Windows: how `uninstall` stops it; there is no SIGTERM). The
    /// local server answers it itself; the recorder never sees it.
    Shutdown,
}

impl Request {
    /// Requests that read stored data: the batch is flushed first, so the answer includes the
    /// last seconds.
    pub fn reads_data(&self) -> bool {
        matches!(
            self,
            Request::Status
                | Request::Flush
                | Request::Metrics { .. }
                | Request::Timeline { .. }
                | Request::Export
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Response {
    pub fn ok(data: impl Serialize) -> Response {
        Response {
            ok: true,
            data: Some(serde_json::to_value(data).unwrap_or(serde_json::Value::Null)),
            error: None,
        }
    }

    pub fn err(e: impl std::fmt::Display) -> Response {
        Response {
            ok: false,
            data: None,
            error: Some(e.to_string()),
        }
    }
}

/// One recorded change, as `probe` shows it: the data as stored, never the raw observation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeEvent {
    pub ts: Ms,
    /// `app`, `window`, `afk`, `browser` or `system`.
    pub kind: String,
    /// `started`, `changed`, `extended`, `gap`, `clock_back`, `dropped`, or for system events
    /// the transition (`lock`, `unlock`, `sleep`, `wake`, `clock_jump`).
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<EventData>,
    /// A one-line summary for people.
    pub text: String,
}

/// The store's user settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsReport {
    pub excluded_apps: Vec<String>,
    pub excluded_domains: Vec<String>,
    pub retention_days: Option<u32>,
    pub paused: Option<PauseState>,
}

/// `status` with the daemon running. No captured data beyond the frontmost app's id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatusReport {
    pub pid: u32,
    pub version: String,
    pub started_ms: Ms,
    pub now_ms: Ms,
    pub db: String,
    /// The daemon's socket, or its named pipe on Windows.
    #[serde(default)]
    pub socket: Option<String>,
    pub key_store: String,
    /// Why the store couldn't be opened, if it couldn't (nothing is recorded meanwhile).
    pub store_error: Option<String>,
    pub sqlcipher: Option<String>,
    pub host: String,
    pub recording: bool,
    pub paused: Option<PauseState>,
    pub locked: bool,
    pub asleep: bool,
    pub idle: Option<bool>,
    /// `None` where the OS needs no grant or there is no watcher.
    pub accessibility: Option<bool>,
    pub accessibility_help: Option<String>,
    /// The frontmost app as stored: its id, or `excluded`.
    pub frontmost: Option<String>,
    pub events_stored: Option<i64>,
    pub pending: usize,
    pub signals: u64,
    pub flushes: u64,
    pub rows_written: u64,
    pub pages_written: i64,
    pub last_flush_ms: Option<Ms>,
    pub dropped_paused: u64,
    pub dropped_locked: u64,
    pub last_retention_ms: Option<Ms>,
    pub watcher: Option<serde_json::Value>,
}
