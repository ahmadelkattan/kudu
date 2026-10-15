//! Replay to the key: each persona week, fed signal by signal through the recorder into an
//! encrypted store, must reproduce its answer key exactly. The keys are computed by
//! `kudu-fixtures` from its own ground-truth script, one cell per second, in a crate that does
//! not depend on this one. The same replay then checks that every planted secret stayed out.

mod common;

use common::*;
use kudu_capture::Ms;
use kudu_core::key::Key;
use kudu_core::metrics::{self, FocusBlock, Metrics, MetricsConfig};
use kudu_core::recorder::Recorder;
use kudu_core::store::Store;
use kudu_core::time::{FixedOffset, WorkingHours, DAY_MS};
use kudu_fixtures::{week, AnswerKey, FocusBlockKey, PersonaId, Week, DEFAULT_SEED};
use std::collections::BTreeMap;
use std::fmt::Debug;

fn config(w: &Week) -> MetricsConfig {
    let wh = &w.settings.working_hours;
    MetricsConfig {
        working_hours: WorkingHours {
            weekdays: wh.weekdays,
            start_min: wh.start_min,
            end_min: wh.end_min,
        },
        focus_max_interruption_ms: w.settings.focus_max_interruption_ms,
        focus_min_block_ms: w.settings.focus_min_block_ms,
    }
}

fn block(b: &FocusBlock) -> FocusBlockKey {
    FocusBlockKey {
        doc: b.doc.clone(),
        app: b.app.clone(),
        title: b.title.clone(),
        start_ms: b.start,
        end_ms: b.end,
        focus_ms: b.focus_ms,
    }
}

fn check<T: PartialEq + Debug>(diffs: &mut Vec<String>, field: &str, got: &T, want: &T) {
    if got != want {
        diffs.push(format!("{field}: got {got:?}\n      want {want:?}"));
    }
}

fn check_map(
    diffs: &mut Vec<String>,
    field: &str,
    got: &BTreeMap<String, Ms>,
    want: &BTreeMap<String, Ms>,
) {
    let mut keys: Vec<&String> = got.keys().chain(want.keys()).collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        let (g, w) = (got.get(k), want.get(k));
        if g != w {
            diffs.push(format!("{field}[{k}]: got {g:?}, want {w:?}"));
        }
    }
}

/// Every field of the key, compared; returns what differs.
fn compare(m: &Metrics, k: &AnswerKey) -> Vec<String> {
    let mut d = Vec::new();
    check(&mut d, "active_ms", &m.active_ms, &k.active_ms);
    check(&mut d, "excluded_ms", &m.excluded_ms, &k.excluded_ms);
    check(&mut d, "idle_ms", &m.idle_ms, &k.idle_ms);
    check(&mut d, "locked_ms", &m.locked_ms, &k.locked_ms);
    check(&mut d, "asleep_ms", &m.asleep_ms, &k.asleep_ms);
    check_map(&mut d, "per_app_ms", &m.per_app_ms, &k.per_app_ms);
    check_map(&mut d, "per_doc_ms", &m.per_doc_ms, &k.per_doc_ms);
    check_map(&mut d, "per_domain_ms", &m.per_domain_ms, &k.per_domain_ms);
    check(&mut d, "switches", &m.switches, &k.switches);
    check(
        &mut d,
        "switches_by_hour",
        &m.switches_by_hour,
        &k.switches_by_hour,
    );
    check(
        &mut d,
        "active_by_hour",
        &m.active_by_hour,
        &k.active_by_hour,
    );
    check_map(&mut d, "active_by_day", &m.active_by_day, &k.active_by_day);
    check(
        &mut d,
        "after_hours_ms",
        &m.after_hours_ms,
        &k.after_hours_ms,
    );
    let blocks: Vec<FocusBlockKey> = m.focus_blocks.iter().map(block).collect();
    if blocks != k.focus_blocks {
        d.push(format!(
            "focus_blocks: got {} blocks, want {}",
            blocks.len(),
            k.focus_blocks.len()
        ));
        for (i, (g, w)) in blocks.iter().zip(&k.focus_blocks).enumerate() {
            if g != w {
                d.push(format!(
                    "  first difference at block {i}: got {g:?}\n      want {w:?}"
                ));
                break;
            }
        }
    }
    check(
        &mut d,
        "longest_focus",
        &m.longest_focus.as_ref().map(block),
        &k.longest_focus,
    );
    d
}

fn replay(persona: PersonaId) {
    let w = week(persona, DEFAULT_SEED);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replay.db");
    let key = Key::generate().unwrap();
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    rec.set_user_exclusions(
        &w.settings.user_excluded_apps,
        &w.settings.user_excluded_domains,
        w.from_ms - DAY_MS,
    )
    .unwrap();
    let mut signals = 0u64;
    for s in w.signals() {
        rec.signal(&s).unwrap();
        signals += 1;
        // The daemon flushes about once a second (four signals here); every 60 signals keeps
        // the replay fast while still writing tens of thousands of batches a week.
        if signals.is_multiple_of(60) {
            rec.flush().unwrap();
        }
    }
    let store = rec.into_store().unwrap();

    // 1. The week reproduces its key, field by field.
    let tz = FixedOffset::minutes(w.settings.tz_offset_min);
    let cfg = config(&w);
    let m = metrics::compute(&store, &w.host, w.from_ms, w.to_ms, &cfg, &tz).unwrap();
    let diffs = compare(&m, &w.key);
    assert!(
        diffs.is_empty(),
        "{} week ({signals} signals) differs from its answer key:\n  {}",
        persona.slug(),
        diffs.join("\n  ")
    );
    // Each day on its own range reproduces the per-day key too (clipping at range edges).
    for (i, (date, want)) in w.key.active_by_day.iter().enumerate() {
        let from =
            kudu_core::time::local_midnight(&tz, kudu_core::time::Date::parse(date).unwrap());
        let day = metrics::compute(&store, &w.host, from, from + DAY_MS, &cfg, &tz).unwrap();
        assert_eq!(day.active_ms, *want, "{} day {i} ({date})", persona.slug());
    }
    assert!(m.active_ms > 0 && m.excluded_ms > 0 && m.switches > 0 && m.longest_focus.is_some());

    // 2. Planted secrets never land: not in queries, export, decrypted pages, WAL or raw bytes.
    let mut export = Vec::new();
    store.export_json(&mut export).unwrap();
    let live = [decrypted_db(&path, &key), decrypted_wal(&path, &key)].concat();
    store.checkpoint().unwrap();
    let checkpointed = decrypted_db(&path, &key);
    let raw = raw_bytes(&path);
    let texts: Vec<u8> = store
        .events(&w.host, w.from_ms - DAY_MS, w.to_ms + DAY_MS)
        .unwrap()
        .iter()
        .flat_map(|e| e.event.data.strings().join("\n").into_bytes())
        .collect();
    assert!(!w.planted.is_empty());
    for p in &w.planted {
        for (name, bytes) in [
            ("queries", &texts),
            ("export", &export),
            ("decrypted file + WAL", &live),
            ("decrypted file after checkpoint", &checkpointed),
            ("raw bytes", &raw),
        ] {
            assert!(
                !contains(bytes, p),
                "{}: planted {p:?} found in {name}",
                persona.slug()
            );
        }
    }
    for s in &w.must_appear {
        assert!(
            contains(&texts, s),
            "{}: {s:?} should be stored (redacted form)",
            persona.slug()
        );
        assert!(
            contains(&live, s),
            "{}: the page decryptor should see {s:?}",
            persona.slug()
        );
        assert!(
            !contains(&raw, s),
            "{}: {s:?} readable without the key",
            persona.slug()
        );
    }
    eprintln!(
        "{}: {signals} signals → {} events; active {:.1} h, excluded {} min, {} switches, longest focus {} min",
        persona.slug(),
        store.events(&w.host, w.from_ms - DAY_MS, w.to_ms + DAY_MS).unwrap().len(),
        m.active_ms as f64 / 3.6e6,
        m.excluded_ms / 60_000,
        m.switches,
        m.longest_focus.as_ref().map(|b| b.focus_ms / 60_000).unwrap_or(0),
    );
}

#[test]
fn multi_hat_week_replays_to_its_key() {
    replay(PersonaId::MultiHat);
}

#[test]
fn freelancer_week_replays_to_its_key() {
    replay(PersonaId::Freelancer);
}

#[test]
fn employee_week_replays_to_its_key() {
    replay(PersonaId::Employee);
}
