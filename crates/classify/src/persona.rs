//! The persona weeks as an eval (I5): a week goes through the whole pipeline as a person would
//! take it. Its signals are recorded into a scratch store; the suggester proposes contexts; a
//! simulated person confirms each proposal whose time is mostly one true context (naming it
//! after that context, merging it into one already confirmed), and rejects the rest; the rules
//! (and the model, if given) classify the week; the week's own truth is the answer key.

use crate::eval::{self, Report, Truth};
use crate::job;
use crate::model::Sidecar;
use crate::suggest::{self, Anchor, SuggestInput, Suggestion};
use kudu_core::contexts::{Activity, Classified, Mode, RuleSource, StaticRepos};
use kudu_core::key::Key;
use kudu_core::metrics;
use kudu_core::recorder::Recorder;
use kudu_core::segments::Segment;
use kudu_core::store::Store;
use kudu_core::time::{FixedOffset, DAY_MS};
use kudu_core::tools::Registry;
use kudu_core::Ms;
use kudu_fixtures::{week, PersonaId, Week, DEFAULT_SEED};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// A persona week recorded into a scratch store.
pub struct Run {
    pub week: Week,
    pub store: Store,
    pub segs: Vec<Segment>,
    pub repos: StaticRepos,
    pub tz: FixedOffset,
    pub truth: Vec<Truth>,
}

/// Records a persona week into a new store at `db` (as the daemon would, signal by signal).
pub fn record(persona: PersonaId, db: &Path) -> Result<Run, String> {
    let e = |e: kudu_core::Error| e.to_string();
    let w = week(persona, DEFAULT_SEED);
    let key = Key::generate().map_err(e)?;
    let mut rec = Recorder::new(Store::open_with_key(db, &key).map_err(e)?).map_err(e)?;
    rec.set_user_exclusions(
        &w.settings.user_excluded_apps,
        &w.settings.user_excluded_domains,
        w.from_ms - DAY_MS,
    )
    .map_err(e)?;
    for (n, s) in w.signals().enumerate() {
        rec.signal(&s).map_err(e)?;
        if n % 1000 == 999 {
            rec.flush().map_err(e)?;
        }
    }
    let store = rec.into_store().map_err(e)?;
    let segs = metrics::timeline(&store, &w.host, w.from_ms, w.to_ms).map_err(e)?;
    let truth = w
        .truth()
        .into_iter()
        .map(|t| Truth {
            start: t.start_ms,
            end: t.end_ms,
            context: t.context,
            activity: Activity::parse(&t.activity).expect("a persona's activity is a known one"),
        })
        .collect();
    Ok(Run {
        repos: StaticRepos(
            w.repos
                .iter()
                .map(|(r, id)| (r.to_string(), id.to_string()))
                .collect(),
        ),
        tz: FixedOffset::minutes(w.settings.tz_offset_min),
        week: w,
        store,
        segs,
        truth,
    })
}

/// What the simulated person did with one proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Confirmed as a new context, with the true context's name and mode.
    Confirmed(String),
    /// Its rules added to a context already confirmed.
    Merged(String),
    Rejected,
}

/// The true context most of a proposal's time belongs to, and that share. A proposal's time is
/// its evidence anchors' stretches.
fn majority(run: &Run, classified: &[Classified], s: &Suggestion) -> (Option<String>, f64) {
    let anchors: Vec<&Anchor> = s.evidence.iter().map(|e| &e.anchor).collect();
    let mut by: BTreeMap<Option<String>, Ms> = BTreeMap::new();
    let mut total = 0;
    for c in classified {
        if !anchors.contains(&&suggest::anchor_of(&c.stretch.item, &run.repos)) {
            continue;
        }
        for &(ps, pe) in &c.stretch.pieces {
            for t in run.truth.iter().filter(|t| t.start < pe && t.end > ps) {
                let ms = pe.min(t.end) - ps.max(t.start);
                *by.entry(t.context.clone()).or_default() += ms;
                total += ms;
            }
        }
    }
    by.into_iter()
        .max_by_key(|(_, ms)| *ms)
        .map(|(c, ms)| (c, ms as f64 / total.max(1) as f64))
        .unwrap_or((None, 0.0))
}

/// Confirms, merges or rejects every proposal as a person who knows the truth would.
pub fn simulate_person(
    run: &mut Run,
    classified: &[Classified],
    suggestions: &[Suggestion],
) -> Result<Vec<(Suggestion, Decision)>, String> {
    let e = |e: kudu_core::Error| e.to_string();
    let mut out = Vec::new();
    for s in suggestions {
        let (truth, share) = majority(run, classified, s);
        let decision = match truth {
            Some(name) if share > 0.5 => {
                let existing = run.store.context_named(&name).map_err(e)?;
                let (id, decision) = match existing {
                    Some(c) => (c.id, Decision::Merged(name.clone())),
                    None => {
                        let mode = run
                            .week
                            .contexts
                            .iter()
                            .find(|(n, _)| *n == name)
                            .and_then(|(_, m)| Mode::parse(m));
                        let id = run
                            .store
                            .create_context(&name, mode, Some(&s.anchor))
                            .map_err(e)?;
                        (id, Decision::Confirmed(name.clone()))
                    }
                };
                for r in &s.rules {
                    run.store
                        .add_rule(r.kind, &r.pattern, Some(id), None, RuleSource::Suggested)
                        .map_err(e)?;
                }
                decision
            }
            _ => {
                run.store.reject_suggestion(&s.anchor).map_err(e)?;
                Decision::Rejected
            }
        };
        out.push((s.clone(), decision));
    }
    Ok(out)
}

/// The persona eval's outcome.
pub struct Outcome {
    pub decisions: Vec<(Suggestion, Decision)>,
    pub report: Report,
    pub job: Option<job::JobReport>,
}

/// The whole pipeline on a recorded week. `sidecar` starts the model, if it is to be used.
pub fn evaluate(
    run: &mut Run,
    sidecar: Option<&dyn Fn() -> Result<Sidecar, String>>,
) -> Result<Outcome, String> {
    let e = |e: kudu_core::Error| e.to_string();
    let registry = Registry::builtin();
    let before = run.store.classify(&run.segs, &run.repos).map_err(e)?;
    let suggestions = suggest::suggest(&SuggestInput {
        classified: &before,
        repos: &run.repos,
        registry,
        hidden: &[],
        tz: &run.tz,
    });
    let decisions = simulate_person(run, &before, &suggestions)?;
    let mut classified = run.store.classify(&run.segs, &run.repos).map_err(e)?;
    let mut fresh = HashSet::new();
    let mut job_report = None;
    if let Some(start) = sidecar {
        let contexts = run.store.contexts().map_err(e)?;
        let rules = run.store.rules().map_err(e)?;
        let queries = job::queries(&classified, &contexts);
        let (answers, report) =
            job::ask(start()?, &queries, &contexts, &rules, registry, &mut || {
                true
            })?;
        if std::env::var_os("PERSONA_SHOW_ANSWERS").is_some() {
            // Persona weeks only: their titles are made up.
            for (q, (_, a)) in queries.iter().zip(&answers) {
                eprintln!(
                    "    {:?} | {:?} -> {:?} {:.2} / {:?} {:.2}",
                    q.item.title, q.item.doc, a.context, a.p_context, a.activity, a.p_activity
                );
            }
        }
        fresh = answers.iter().map(|(k, _)| k.clone()).collect();
        run.store.put_answers(&answers, "persona-eval").map_err(e)?;
        classified = run.store.classify(&run.segs, &run.repos).map_err(e)?;
        job_report = Some(report);
    }
    let contexts = run.store.contexts().map_err(e)?;
    let report = eval::evaluate(&classified, &contexts, &run.truth, &fresh);
    Ok(Outcome {
        decisions,
        report,
        job: job_report,
    })
}
