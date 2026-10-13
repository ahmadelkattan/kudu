//! Hand-checked raster scenarios: tiny scripts with a known-by-hand answer, used to validate
//! `key::compute_key` independently of the large persona weeks.

use crate::content::{App, Expect, WindowContent};
use crate::key::compute_key;
use crate::script::Script;
use crate::timeline::build_timeline;
use crate::{Settings, WorkingHours};

const DOC_A: App = App::new("com.x.doca", "Doc A", "com.x.doca");
const SLACK: App = App::new("com.x.slack", "Slack", "com.x.slack");

fn settings() -> Settings {
    Settings {
        tz_offset_min: 0,
        working_hours: WorkingHours {
            weekdays: [true; 7],
            start_min: 0,
            end_min: 24 * 60,
        },
        focus_max_interruption_ms: 120_000,
        focus_min_block_ms: 600_000,
        user_excluded_domains: vec![],
        user_excluded_apps: vec![],
    }
}

fn doc_a() -> WindowContent {
    WindowContent::new(&DOC_A, "Doc A", Expect::doc("doc-a"))
}

fn slack() -> WindowContent {
    WindowContent::new(&SLACK, "Slack", Expect::none())
}

/// 10 min doc A, 60s Slack (doesn't end the block), 5 min doc A, 3 min idle (ends the block,
/// >= the 120s interruption limit), 2 min doc A (a second, short block).
#[test]
fn merges_short_interruption_but_idle_ends_block() {
    let mut script = Script::new();
    script.r#use(doc_a(), 600); // 10 min
    script.r#use(slack(), 60); // 60s: under the 120s limit, block continues
    script.r#use(doc_a(), 300); // 5 min
    script.idle(180); // 3 min: at the 120s limit, ends the block
    script.r#use(doc_a(), 120); // 2 min: a new, separate (short) block

    let tl = build_timeline(&script);
    let settings = settings();
    let to_ms = tl.total_real_ms;
    let key = compute_key(&tl, &settings, "hand", 0, "h", 0, to_ms);

    assert_eq!(key.active_ms, (600 + 60 + 300 + 120) * 1000);
    assert_eq!(key.idle_ms, 180 * 1000);
    assert_eq!(key.excluded_ms, 0);
    assert_eq!(
        *key.per_doc_ms.get("doc-a").unwrap(),
        (600 + 300 + 120) * 1000
    );
    assert_eq!(
        *key.per_app_ms.get("com.x.doca").unwrap(),
        (600 + 300 + 120) * 1000
    );
    assert_eq!(*key.per_app_ms.get("com.x.slack").unwrap(), 60 * 1000);
    // Switches: doc A -> Slack, Slack -> doc A. The transitions across idle don't count.
    assert_eq!(key.switches, 2);

    assert_eq!(key.focus_blocks.len(), 1);
    let b = &key.focus_blocks[0];
    assert_eq!(b.doc, "doc-a");
    assert_eq!(b.focus_ms, (600 + 300) * 1000);
    assert_eq!(b.start_ms, 0);
    assert_eq!(b.end_ms, (600 + 60 + 300) * 1000);

    let longest = key.longest_focus.as_ref().unwrap();
    assert_eq!(longest.focus_ms, (600 + 300) * 1000);
    assert_eq!(longest.start_ms, 0);
}

/// An unreported backward clock jump in the middle of continuous doc-A work: the second
/// writer's overlap with the first is discarded (EVENTS.md's "first writer wins"), so real
/// work time is undercounted in wall time, by design.
#[test]
fn backward_clock_jump_first_writer_wins() {
    let mut script = Script::new();
    script.r#use(doc_a(), 600); // wall [0, 600_000)
    script.clock_jump(-120, false);
    script.r#use(doc_a(), 300); // real [600,900) -> wall [480_000, 780_000)

    let tl = build_timeline(&script);
    let settings = settings();
    // Clip the range to cover the whole affected wall span.
    let to_ms = 900_000; // generous upper bound; nothing is emitted past 780_000 anyway
    let key = compute_key(&tl, &settings, "hand", 0, "h", 0, to_ms);

    // Wall union: [0, 600_000) from the first writer, plus [600_000, 780_000) newly claimed by
    // the second (its [480_000, 600_000) portion overlaps the first and is discarded).
    assert_eq!(key.active_ms, 780_000);
    assert_eq!(*key.per_doc_ms.get("doc-a").unwrap(), 780_000);
    assert_eq!(key.switches, 0); // same doc throughout, no identity change
}

/// A lock in the middle of doc-A work always ends the focus block, even though the gap (60s)
/// is under the interruption limit.
#[test]
fn lock_always_ends_a_focus_block() {
    let mut script = Script::new();
    script.r#use(doc_a(), 300); // 5 min
    script.lock(60);
    script.r#use(doc_a(), 300); // 5 min

    let tl = build_timeline(&script);
    let settings = settings();
    let to_ms = tl.total_real_ms;
    let key = compute_key(&tl, &settings, "hand", 0, "h", 0, to_ms);

    assert_eq!(key.active_ms, 600 * 1000);
    assert_eq!(key.locked_ms, 60 * 1000);
    assert_eq!(key.switches, 0); // locked time isn't active/excluded, so no switch is counted

    // Two separate 5-minute blocks, neither reaching the 600s (10 min) minimum.
    assert_eq!(key.focus_blocks.len(), 0);
    let longest = key.longest_focus.as_ref().unwrap();
    assert_eq!(longest.focus_ms, 300 * 1000);
    assert_eq!(longest.start_ms, 0); // tie -> earliest
}
