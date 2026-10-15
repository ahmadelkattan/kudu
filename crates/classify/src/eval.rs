//! The eval: how often the classification agrees with the answer key (the labels, or a persona
//! week's truth), weighted by time, and by where each answer came from.
//!
//! Every second of active, labelled time counts once: its stretch's context and activity type
//! against its label's. "No context" is an answer like any other: a stretch the person says
//! belongs to no context is right when Kudu leaves it unassigned.

use kudu_core::contexts::{Activity, Classified, Context, Source};
use kudu_core::Ms;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One span of the answer key: what the time truly was. The context by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Truth {
    pub start: Ms,
    pub end: Ms,
    pub context: Option<String>,
    pub activity: Activity,
}

/// Right and total time, for one source or all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score {
    pub right_ms: Ms,
    pub total_ms: Ms,
}

impl Score {
    pub fn accuracy(&self) -> f64 {
        if self.total_ms == 0 {
            0.0
        } else {
            self.right_ms as f64 / self.total_ms as f64
        }
    }

    fn add(&mut self, right: bool, ms: Ms) {
        self.total_ms += ms;
        if right {
            self.right_ms += ms;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub all: Score,
    /// By where the answer came from: `rule`, `builtin`, `cache`, `model`, `neighbours`, `none`.
    pub by_source: BTreeMap<String, Score>,
    /// The largest disagreements: (truth, answer, time), most time first, at most ten.
    pub confusions: Vec<(String, String, Ms)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// Labelled active time compared.
    pub labelled_ms: Ms,
    pub stretches: usize,
    pub context: Part,
    pub activity: Part,
}

impl Report {
    /// The share of labelled time whose context a rule gave.
    pub fn rules_share(&self) -> f64 {
        share(&self.context, &["rule"])
    }

    /// The share of labelled time whose activity type a rule or the shipped tables gave.
    pub fn activity_rules_share(&self) -> f64 {
        share(&self.activity, &["rule", "builtin"])
    }

    /// The share answered by the model (this job's answers and the cache's).
    pub fn model_share(&self) -> f64 {
        share(&self.context, &["model", "cache"])
    }
}

fn share(p: &Part, sources: &[&str]) -> f64 {
    let ms: Ms = sources
        .iter()
        .filter_map(|s| p.by_source.get(*s))
        .map(|s| s.total_ms)
        .sum();
    ms as f64 / p.all.total_ms.max(1) as f64
}

/// Compares classified stretches with the answer key. `fresh` holds the item keys the model
/// answered in this run: their cached answers count as `model`, the others as `cache`.
pub fn evaluate(
    classified: &[Classified],
    contexts: &[Context],
    truth: &[Truth],
    fresh: &std::collections::HashSet<String>,
) -> Report {
    let name = |id: Option<i64>| -> Option<String> {
        id.and_then(|id| contexts.iter().find(|c| c.id == id))
            .map(|c| c.name.clone())
    };
    let source = |s: Source, key: &str| -> String {
        match s {
            Source::Cache if fresh.contains(key) => Source::Model.as_str().into(),
            other => other.as_str().into(),
        }
    };
    let mut r = Report::default();
    let mut ctx_conf: BTreeMap<(String, String), Ms> = BTreeMap::new();
    let mut act_conf: BTreeMap<(String, String), Ms> = BTreeMap::new();
    let mut k = 0;
    for c in classified {
        let key = c.stretch.item.key();
        let mut counted = false;
        for &(ps, pe) in &c.stretch.pieces {
            // Truth spans are sorted and disjoint; walk them alongside.
            while k > 0 && truth[k - 1].end > ps {
                k -= 1;
            }
            while k < truth.len() && truth[k].end <= ps {
                k += 1;
            }
            let mut j = k;
            while j < truth.len() && truth[j].start < pe {
                let t = &truth[j];
                let ms = pe.min(t.end) - ps.max(t.start);
                if ms > 0 {
                    counted = true;
                    r.labelled_ms += ms;
                    let got_c = name(c.context);
                    let right_c = got_c == t.context;
                    r.context.all.add(right_c, ms);
                    r.context
                        .by_source
                        .entry(source(c.context_source, &key))
                        .or_default()
                        .add(right_c, ms);
                    if !right_c {
                        *ctx_conf
                            .entry((
                                t.context.clone().unwrap_or_else(|| "(none)".into()),
                                got_c.unwrap_or_else(|| "(none)".into()),
                            ))
                            .or_default() += ms;
                    }
                    let right_a = c.activity == Some(t.activity);
                    r.activity.all.add(right_a, ms);
                    r.activity
                        .by_source
                        .entry(source(c.activity_source, &key))
                        .or_default()
                        .add(right_a, ms);
                    if !right_a {
                        *act_conf
                            .entry((
                                t.activity.as_str().into(),
                                c.activity.map(|a| a.as_str()).unwrap_or("(none)").into(),
                            ))
                            .or_default() += ms;
                    }
                }
                j += 1;
            }
        }
        if counted {
            r.stretches += 1;
        }
    }
    let top = |m: BTreeMap<(String, String), Ms>| {
        let mut v: Vec<(String, String, Ms)> =
            m.into_iter().map(|((a, b), ms)| (a, b, ms)).collect();
        v.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| (&a.0, &a.1).cmp(&(&b.0, &b.1))));
        v.truncate(10);
        v
    };
    r.context.confusions = top(ctx_conf);
    r.activity.confusions = top(act_conf);
    r
}

fn pct(x: f64) -> String {
    format!("{:.1}%", x * 100.0)
}

fn hm(ms: Ms) -> String {
    let m = ms / 60_000;
    format!("{}:{:02}", m / 60, m % 60)
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "labelled active time {} in {} stretches",
            hm(self.labelled_ms),
            self.stretches
        )?;
        for (title, part) in [
            ("context", &self.context),
            ("activity type", &self.activity),
        ] {
            writeln!(
                f,
                "{title} accuracy: {} ({} of {})",
                pct(part.all.accuracy()),
                hm(part.all.right_ms),
                hm(part.all.total_ms)
            )?;
            for (src, s) in &part.by_source {
                writeln!(
                    f,
                    "  {src:<11} {:>6} of the time, {:>6} right",
                    pct(s.total_ms as f64 / part.all.total_ms.max(1) as f64),
                    pct(s.accuracy())
                )?;
            }
            for (t, g, ms) in part.confusions.iter().take(5) {
                writeln!(f, "  missed: {t} taken for {g}, {}", hm(*ms))?;
            }
        }
        writeln!(
            f,
            "rules covered {} of the time's contexts and {} of its activity types; the model {}",
            pct(self.rules_share()),
            pct(self.activity_rules_share()),
            pct(self.model_share())
        )
    }
}
