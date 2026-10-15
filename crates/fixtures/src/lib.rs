//! Deterministic synthetic persona weeks with independently computed answer keys and planted
//! privacy traps. See `docs/EVENTS.md` and `docs/METRICS.md` for the contracts this crate
//! implements twice, on purpose: once as signals (`Week::signals`), once as ground truth
//! (`Week::key`), by two different methods, so a core replay test can compare them.

mod civil;
mod content;
#[cfg(test)]
mod hand_checked;
mod key;
mod personas;
mod rng;
mod script;
mod timeline;

use std::collections::BTreeMap;
use std::io::Write;

use serde::{Deserialize, Serialize};

pub use kudu_capture as capture;

use timeline::{build_timeline, Buckets, Signals, Timeline};

/// The default seed the committed answer keys (`crates/fixtures/keys/*.json`) were generated
/// with.
pub const DEFAULT_SEED: u64 = 20261013;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PersonaId {
    MultiHat,
    Freelancer,
    Employee,
}

impl PersonaId {
    pub const ALL: [PersonaId; 3] = [
        PersonaId::MultiHat,
        PersonaId::Freelancer,
        PersonaId::Employee,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            PersonaId::MultiHat => "multi-hat",
            PersonaId::Freelancer => "freelancer",
            PersonaId::Employee => "employee",
        }
    }

    pub fn parse(s: &str) -> Option<PersonaId> {
        PersonaId::ALL.into_iter().find(|p| p.slug() == s)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkingHours {
    /// Monday = index 0.
    pub weekdays: [bool; 7],
    /// Minutes after local midnight, inclusive start.
    pub start_min: u32,
    /// Minutes after local midnight, exclusive end.
    pub end_min: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub tz_offset_min: i32,
    pub working_hours: WorkingHours,
    pub focus_max_interruption_ms: i64,
    pub focus_min_block_ms: i64,
    pub user_excluded_domains: Vec<String>,
    pub user_excluded_apps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusBlockKey {
    /// The document, for a document block.
    pub doc: Option<String>,
    /// The app and the window's stored title, for a window block (METRICS.md §2).
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub focus_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerKey {
    pub persona: String,
    pub seed: u64,
    pub host: String,
    pub from_ms: i64,
    pub to_ms: i64,
    pub tz_offset_min: i32,
    pub active_ms: i64,
    pub excluded_ms: i64,
    pub idle_ms: i64,
    pub locked_ms: i64,
    pub asleep_ms: i64,
    pub per_app_ms: BTreeMap<String, i64>,
    pub per_doc_ms: BTreeMap<String, i64>,
    pub per_domain_ms: BTreeMap<String, i64>,
    pub switches: u64,
    /// `[weekday][hour]`, weekday Monday = 0, local hour.
    pub switches_by_hour: Vec<Vec<u32>>,
    /// `[weekday][hour]`, weekday Monday = 0, local hour.
    pub active_by_hour: Vec<Vec<i64>>,
    /// Local date `"YYYY-MM-DD"` -> active ms. Only dates with `> 0` are present.
    pub active_by_day: BTreeMap<String, i64>,
    pub after_hours_ms: i64,
    pub focus_blocks: Vec<FocusBlockKey>,
    pub longest_focus: Option<FocusBlockKey>,
}

/// One span of a persona's active time and what it truly was (I5): its context's name (`None`:
/// no context) and its activity type. Excluded time has none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruthSpan {
    pub start_ms: i64,
    pub end_ms: i64,
    pub context: Option<String>,
    pub activity: String,
}

pub struct Week {
    pub persona: PersonaId,
    pub seed: u64,
    pub host: String,
    pub from_ms: i64,
    pub to_ms: i64,
    pub settings: Settings,
    pub key: AnswerKey,
    /// Raw strings that must NEVER be stored anywhere (negative controls).
    pub planted: Vec<String>,
    /// Stored (redacted/normalised) strings that MUST be stored (positive controls).
    pub must_appear: Vec<String>,
    /// The persona's true contexts, `(name, mode)` (I5).
    pub contexts: Vec<(&'static str, &'static str)>,
    /// Git checkouts on the persona's disk, `(root, remote id)` (I5).
    pub repos: Vec<(&'static str, &'static str)>,
    timeline: Timeline,
    buckets: Buckets,
}

impl Week {
    /// Every signal in the order a watcher would send it (real-time order, NOT sorted by wall
    /// ts). Lazy: never materialises the week's signals as a `Vec`.
    pub fn signals(&self) -> impl Iterator<Item = capture::Signal> + '_ {
        Signals::new(&self.timeline, &self.buckets, self.from_ms)
    }

    /// What each span of active time truly was, in time order: the eval's answer key (I5).
    /// Taken from the script's hand-written truth, never computed from signals; wall time
    /// recorded twice (after the clock went back) counts once, the earlier recording winning,
    /// as METRICS.md §1.1 says.
    pub fn truth(&self) -> Vec<TruthSpan> {
        key::truth_spans(&self.timeline, self.from_ms)
    }
}

pub fn week(persona: PersonaId, seed: u64) -> Week {
    let built = match persona {
        PersonaId::MultiHat => personas::multi_hat::build(seed),
        PersonaId::Freelancer => personas::freelancer::build(seed),
        PersonaId::Employee => personas::employee::build(seed),
    };

    let from_ms = civil::local_midnight_utc_ms(2026, 10, 5, built.settings.tz_offset_min);
    let to_ms = from_ms + 7 * 86_400_000;

    let timeline = build_timeline(&built.script);
    assert_eq!(
        timeline.total_real_ms,
        7 * 86_400_000,
        "{}: script must cover exactly one week of real time",
        persona.slug()
    );
    debug_assert_eq!(built.script.total_secs() * 1000, timeline.total_real_ms);

    let buckets = Buckets {
        app: capture::BucketRef::new(capture::BucketKind::App, "fixture-app", built.host.clone()),
        window: capture::BucketRef::new(
            capture::BucketKind::Window,
            "fixture-window",
            built.host.clone(),
        ),
        afk: capture::BucketRef::new(capture::BucketKind::Afk, "fixture-afk", built.host.clone()),
        system: capture::BucketRef::new(
            capture::BucketKind::System,
            "fixture-system",
            built.host.clone(),
        ),
        browser: built.browser_watcher.map(|(watcher, app_id)| {
            capture::BucketRef::browser(watcher, built.host.clone(), app_id)
        }),
    };

    let key = key::compute_key(
        &timeline,
        &built.settings,
        persona.slug(),
        seed,
        &built.host,
        from_ms,
        to_ms,
    );

    Week {
        persona,
        seed,
        host: built.host,
        from_ms,
        to_ms,
        settings: built.settings,
        key,
        planted: built.planted,
        must_appear: built.must_appear,
        contexts: built.contexts,
        repos: built.repos,
        timeline,
        buckets,
    }
}

/// Writes `week.signals()` as JSON Lines (one `serde_json`-encoded `Signal` per line). Returns
/// the number of lines written.
pub fn write_jsonl(week: &Week, w: &mut dyn Write) -> std::io::Result<u64> {
    let mut n = 0u64;
    for signal in week.signals() {
        serde_json::to_writer(&mut *w, &signal)?;
        w.write_all(b"\n")?;
        n += 1;
    }
    Ok(n)
}
