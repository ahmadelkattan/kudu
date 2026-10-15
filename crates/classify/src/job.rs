//! The batch job's core: from a range's classified stretches, what to ask the model (each item
//! once, however many times it was seen), and its answers. Starting the sidecar, the power gate,
//! the daemon and the clock are the caller's (the CLI's `classify`, `label`, `eval`).

use crate::model::{self, Query, RunStats, Sidecar};
use kudu_core::contexts::{Answer, Classified, Context, Rule, Source};
use kudu_core::tools::Registry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Instant;

/// What to ask the model about a range: one query per distinct item (app, document, title)
/// whose context or activity type the rules left open, never one already answered (the cache)
/// and never a generic one (`Classified::ask_*`). In time order of first sight.
pub fn queries(classified: &[Classified], contexts: &[Context]) -> Vec<Query> {
    let mut by_key: BTreeMap<String, usize> = BTreeMap::new();
    let mut out: Vec<Query> = Vec::new();
    for c in classified {
        if !c.ask_context && !c.ask_activity {
            continue;
        }
        let key = c.stretch.item.key();
        let known_context = (c.context_source == Source::Rule)
            .then(|| {
                c.context
                    .and_then(|id| contexts.iter().find(|x| x.id == id))
                    .map(|x| x.name.clone())
            })
            .flatten();
        match by_key.get(&key) {
            Some(&i) => {
                let q = &mut out[i];
                q.ask_context |= c.ask_context;
                q.ask_activity |= c.ask_activity;
                if q.known_context.is_none() {
                    q.known_context = known_context;
                }
            }
            None => {
                by_key.insert(key, out.len());
                out.push(Query {
                    item: c.stretch.item.clone(),
                    titles: c.stretch.titles.clone(),
                    known_context,
                    ask_context: c.ask_context,
                    ask_activity: c.ask_activity,
                });
            }
        }
    }
    out
}

/// What a job did, in counts and times only (never a title).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JobReport {
    pub asked: usize,
    pub answered: usize,
    pub prefix_tokens: u64,
    /// From the sidecar's start to the last answer.
    pub ask_ms: u64,
    pub sidecar: Option<RunStats>,
    /// Stopped early (the person came back, or the battery fell).
    pub stopped_early: bool,
}

/// Asks a started sidecar every query, then ends it. `keep_going` is asked before each query;
/// `false` stops the job there (what was answered is kept). Answers come back keyed by item.
pub fn ask(
    mut sidecar: Sidecar,
    queries: &[Query],
    contexts: &[Context],
    rules: &[Rule],
    registry: &Registry,
    keep_going: &mut dyn FnMut() -> bool,
) -> Result<(Vec<(String, Answer)>, JobReport), String> {
    let started = Instant::now();
    let mut report = JobReport {
        asked: queries.len(),
        ..Default::default()
    };
    let result = (|| {
        report.prefix_tokens = sidecar.prefix(&model::prefix(contexts, rules, registry))?;
        let mut answers = Vec::with_capacity(queries.len());
        for (i, q) in queries.iter().enumerate() {
            if !keep_going() {
                report.stopped_early = true;
                break;
            }
            let steps = model::steps(q, contexts);
            if steps.is_empty() {
                continue;
            }
            let chosen = sidecar.item(i as u64, &model::item_text(q, registry), &steps)?;
            answers.push((q.item.key(), model::answer(q, &chosen, contexts)));
        }
        Ok::<_, String>(answers)
    })();
    report.ask_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(answers) => {
            report.answered = answers.len();
            report.sidecar = Some(sidecar.finish()?);
            Ok((answers, report))
        }
        Err(e) => {
            sidecar.kill();
            Err(e)
        }
    }
}
