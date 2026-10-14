//! What the store holds: buckets and events. See `docs/EVENTS.md`.

use crate::Ms;
use kudu_capture::BucketKind;
use serde::{Deserialize, Serialize};

/// The data of one stored event, after privacy rules. Two heartbeats merge only when their data
/// is equal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventData {
    App {
        app_id: String,
        app_name: String,
    },
    Window {
        app_id: String,
        title: String,
        doc: Option<String>,
        url: Option<String>,
        domain: Option<String>,
        edited: bool,
        untitled: bool,
    },
    Afk {
        idle: bool,
    },
    Browser {
        url: String,
        domain: Option<String>,
        title: String,
    },
    Locked,
    Asleep,
    ClockJump {
        delta_ms: i64,
    },
    /// Time in an excluded app, private window or excluded domain. Nothing else is kept.
    Excluded,
}

/// The `kind` column of the `events` table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub(crate) enum DataKind {
    Excluded = 0,
    App = 1,
    Window = 2,
    Afk = 3,
    Browser = 4,
    Locked = 5,
    Asleep = 6,
    ClockJump = 7,
}

pub(crate) const FLAG_EDITED: i64 = 1;
pub(crate) const FLAG_UNTITLED: i64 = 2;
pub(crate) const FLAG_IDLE: i64 = 4;

impl EventData {
    pub(crate) fn data_kind(&self) -> DataKind {
        match self {
            EventData::App { .. } => DataKind::App,
            EventData::Window { .. } => DataKind::Window,
            EventData::Afk { .. } => DataKind::Afk,
            EventData::Browser { .. } => DataKind::Browser,
            EventData::Locked => DataKind::Locked,
            EventData::Asleep => DataKind::Asleep,
            EventData::ClockJump { .. } => DataKind::ClockJump,
            EventData::Excluded => DataKind::Excluded,
        }
    }

    pub fn is_excluded(&self) -> bool {
        matches!(self, EventData::Excluded)
    }

    /// The app id this data names, if any.
    pub fn app_id(&self) -> Option<&str> {
        match self {
            EventData::App { app_id, .. } | EventData::Window { app_id, .. } => Some(app_id),
            _ => None,
        }
    }

    /// Every free-text or id string the event carries, for tests and audits.
    pub fn strings(&self) -> Vec<&str> {
        match self {
            EventData::App { app_id, app_name } => vec![app_id, app_name],
            EventData::Window {
                app_id,
                title,
                doc,
                url,
                domain,
                ..
            } => {
                let mut v = vec![app_id.as_str(), title.as_str()];
                v.extend(doc.as_deref());
                v.extend(url.as_deref());
                v.extend(domain.as_deref());
                v
            }
            EventData::Browser { url, domain, title } => {
                let mut v = vec![url.as_str(), title.as_str()];
                v.extend(domain.as_deref());
                v
            }
            _ => vec![],
        }
    }
}

/// An interval `[start, end]` with its data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub start: Ms,
    pub end: Ms,
    pub data: EventData,
}

impl Event {
    pub fn duration(&self) -> Ms {
        self.end - self.start
    }
}

/// An event as read back from the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredEvent {
    pub id: i64,
    pub bucket_id: i64,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bucket {
    pub id: i64,
    pub kind: BucketKind,
    pub watcher: String,
    pub host: String,
    /// Browser buckets: the browser's app id.
    pub app: Option<String>,
}
