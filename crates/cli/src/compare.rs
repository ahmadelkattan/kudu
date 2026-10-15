//! Compares a computed [`Metrics`] against a fixture's [`AnswerKey`], field by field.
//!
//! The approach is copied from `crates/core/tests/replay.rs` (`compare`/`check`/`check_map`/
//! `block`), with one difference: a map field's diff is capped at [`MAX_MAP_DIFFS`] lines, since
//! the `key` subcommand prints one line per difference.

use kudu_core::metrics::{FocusBlock, Metrics};
use kudu_core::Ms;
use kudu_fixtures::{AnswerKey, FocusBlockKey};
use std::collections::BTreeMap;
use std::fmt::Debug;

/// The fields `compare` checks, in the order it checks them. The `key` subcommand reports
/// `ok`/`MISMATCH` for each of these.
pub const FIELDS: &[&str] = &[
    "active_ms",
    "excluded_ms",
    "idle_ms",
    "locked_ms",
    "asleep_ms",
    "per_app_ms",
    "per_doc_ms",
    "per_domain_ms",
    "switches",
    "switches_by_hour",
    "active_by_hour",
    "active_by_day",
    "after_hours_ms",
    "focus_blocks",
    "longest_focus",
];

/// The most differing keys of one map field that are reported.
const MAX_MAP_DIFFS: usize = 10;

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
    let mut shown = 0;
    for k in keys {
        let (g, w) = (got.get(k), want.get(k));
        if g != w {
            if shown < MAX_MAP_DIFFS {
                diffs.push(format!("{field}[{k}]: got {g:?}, want {w:?}"));
            }
            shown += 1;
        }
    }
}

/// Every field of the key, compared against the metrics; returns what differs. Empty when
/// `m` reproduces `k` exactly.
pub fn compare(m: &Metrics, k: &AnswerKey) -> Vec<String> {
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
        let mut msg = format!(
            "focus_blocks: got {} blocks, want {}",
            blocks.len(),
            k.focus_blocks.len()
        );
        if let Some((i, (g, w))) = blocks
            .iter()
            .zip(&k.focus_blocks)
            .enumerate()
            .find(|(_, (g, w))| g != w)
        {
            msg.push_str(&format!(
                "\n  first difference at block {i}: got {g:?}\n      want {w:?}"
            ));
        }
        d.push(msg);
    }
    check(
        &mut d,
        "longest_focus",
        &m.longest_focus.as_ref().map(block),
        &k.longest_focus,
    );
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Metrics, AnswerKey) {
        let m = Metrics {
            from: 0,
            to: 1000,
            active_ms: 100,
            excluded_ms: 0,
            idle_ms: 0,
            locked_ms: 0,
            asleep_ms: 0,
            per_app_ms: BTreeMap::new(),
            per_doc_ms: BTreeMap::new(),
            per_domain_ms: BTreeMap::new(),
            switches: 3,
            switches_by_hour: vec![vec![0; 24]; 7],
            active_by_hour: vec![vec![0; 24]; 7],
            active_by_day: BTreeMap::new(),
            after_hours_ms: 0,
            focus_blocks: Vec::new(),
            longest_focus: None,
            per_context_ms: BTreeMap::new(),
            unassigned_ms: 0,
            per_activity_ms: BTreeMap::new(),
            untyped_ms: 0,
            preferred_for: Vec::new(),
        };
        let k = AnswerKey {
            persona: "x".into(),
            seed: 1,
            host: "h".into(),
            from_ms: 0,
            to_ms: 1000,
            tz_offset_min: 0,
            active_ms: 100,
            excluded_ms: 0,
            idle_ms: 0,
            locked_ms: 0,
            asleep_ms: 0,
            per_app_ms: BTreeMap::new(),
            per_doc_ms: BTreeMap::new(),
            per_domain_ms: BTreeMap::new(),
            switches: 3,
            switches_by_hour: vec![vec![0; 24]; 7],
            active_by_hour: vec![vec![0; 24]; 7],
            active_by_day: BTreeMap::new(),
            after_hours_ms: 0,
            focus_blocks: Vec::new(),
            longest_focus: None,
        };
        (m, k)
    }

    #[test]
    fn equal_metrics_give_no_diffs() {
        let (m, k) = sample();
        assert!(compare(&m, &k).is_empty());
    }

    #[test]
    fn switches_mismatch_gives_one_line() {
        let (mut m, k) = sample();
        m.switches = 4;
        let diffs = compare(&m, &k);
        assert_eq!(diffs.len(), 1);
        assert!(diffs[0].contains("switches"));
    }
}
