//! Title churn (I4, Part 0): an hour of titles that change by themselves (the spinner Claude
//! Code draws in Terminal's title, Slack's unread counter, an unknown spinner, a progress
//! percentage) goes through the recorder and the store, and comes out as a handful of events.
//! Before Part 0 the same hour stored one event per frame: about 850 an hour on 15 Oct.

mod common;

use common::*;
use kudu_capture::Ms;
use kudu_core::key::MemoryKeyProvider;
use kudu_core::model::EventData;
use kudu_core::privacy::title::is_spinner_glyph;
use kudu_core::recorder::Recorder;
use kudu_core::store::Store;

const T0: Ms = 1_792_000_000_000;
const TERMINAL: &str = "com.apple.Terminal";
const SLACK: &str = "com.tinyspeck.slackmacgap";

/// What the watcher sends at second `s` of the hour: the frontmost app and its window title.
fn hour(s: i64) -> (&'static str, String) {
    const BRAILLE: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    match s {
        // Claude Code working: its spinner alternates every second (the real 15 Oct title).
        0..600 => {
            let f = if s % 2 == 0 { '◐' } else { '◑' };
            (
                TERMINAL,
                format!("repo — {f} I4_TASK — caffeinate ◂ claude --dangerously-skip-permissions — 146×37"),
            )
        }
        // Idle: its star, and Terminal's job is claude alone (a real change).
        600..900 => (
            TERMINAL,
            "repo — ✳ I4_TASK — claude --dangerously-skip-permissions — 146×37".into(),
        ),
        // Slack, its unread counter going up every minute.
        900..1200 => (
            SLACK,
            format!("({}) Slack | #general | Acme", (s - 900) / 60 + 1),
        ),
        // Back in Terminal on another task, with a braille spinner.
        1200..2400 => (
            TERMINAL,
            format!(
                "repo — {} I4_PART_A — caffeinate ◂ claude --dangerously-skip-permissions — 146×37",
                BRAILLE[(s % 10) as usize]
            ),
        ),
        // A spinner the normaliser doesn't know: only the fold keeps it to one event.
        2400..3000 => {
            let f = if s % 2 == 0 { '◇' } else { '◆' };
            (TERMINAL, format!("repo — {f} build — make — 146×37"))
        }
        // A progress percentage every two seconds.
        _ => (
            TERMINAL,
            format!("repo — {}% — rsync — 146×37", ((s - 3000) / 2).min(100)),
        ),
    }
}

#[test]
fn an_hour_of_spinners_and_counters_is_a_handful_of_events() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyProvider::new();
    let store = Store::open(&dir.path().join(kudu_brand::DB_FILE), &keys).unwrap();
    let mut rec = Recorder::new(store).unwrap();
    let mut raw_changes = 0;
    let mut last = String::new();
    for s in 0..3600 {
        let ts = T0 + s * 1000;
        let (app, title) = hour(s);
        if title != last {
            raw_changes += 1;
            last = title.clone();
        }
        rec.signal(&app_hb(ts, app)).unwrap();
        rec.signal(&window_hb(ts, app, &title, None, false))
            .unwrap();
        if s % 5 == 4 {
            rec.flush().unwrap();
        }
    }
    rec.flush().unwrap();
    assert!(
        raw_changes > 2_500,
        "the hour changes title {raw_changes} times"
    );

    let store = rec.into_store().unwrap();
    let events = store.events(HOST, T0, T0 + 3_600_000).unwrap();
    let windows: Vec<(Ms, Ms, String)> = events
        .iter()
        .filter_map(|e| match &e.event.data {
            EventData::Window { title, .. } => {
                Some((e.event.start - T0, e.event.end - T0, title.clone()))
            }
            _ => None,
        })
        .collect();
    let want = [
        (
            0,
            600_000,
            "repo — I4_TASK — caffeinate ◂ claude --dangerously-skip-permissions — 146×37",
        ),
        (
            600_000,
            900_000,
            "repo — I4_TASK — claude --dangerously-skip-permissions — 146×37",
        ),
        (900_000, 1_200_000, "Slack | #general | Acme"),
        (
            1_200_000,
            2_400_000,
            "repo — I4_PART_A — caffeinate ◂ claude --dangerously-skip-permissions — 146×37",
        ),
        (2_400_000, 3_000_000, "repo — ◇ build — make — 146×37"),
        (3_000_000, 3_599_000, "repo — rsync — 146×37"),
    ];
    let want: Vec<(Ms, Ms, String)> = want
        .iter()
        .map(|(s, e, t)| (*s, *e, t.to_string()))
        .collect();
    assert_eq!(
        windows, want,
        "{raw_changes} title changes in, these events out"
    );
    // The real changes still split: a new task, an idle Claude, another app, another job.
    // No known spinner glyph is stored.
    for (_, _, t) in &windows[..4] {
        assert!(!t.chars().any(is_spinner_glyph), "{t}");
    }
    assert_eq!(store.event_count().unwrap(), windows.len() as i64 + 3);
}
