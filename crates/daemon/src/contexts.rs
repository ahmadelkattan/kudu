//! Contexts over the socket (I5): the daemon is the single writer, so confirming a context,
//! adding a rule, storing the model's answers or a label goes through it. Classification runs
//! here too (rules, tables, cached answers, neighbours: milliseconds a day); the model never
//! does. With no daemon running, the CLI calls [`handle`] on the store it opened itself.

use kudu_core::contexts::{Activity, Answer, Context, FsRepos, Mode, Rule, RuleKind, RuleSource};
use kudu_core::store::{Label, Store};
use kudu_core::{metrics, Ms, Result};
use serde::{Deserialize, Serialize};

/// The settings key of the model's switch (on unless turned off).
pub const SETTING_MODEL_ENABLED: &str = "classify_model_enabled";
/// The settings key of the last batch job's summary (counts and times only).
pub const SETTING_LAST_JOB: &str = "classify_last_job";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRule {
    pub kind: RuleKind,
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ContextsRequest {
    /// Contexts, rules, rejected suggestions, the cache's size, the model's switch.
    State,
    /// A range's stretches, classified.
    Classify {
        from_ms: Ms,
        to_ms: Ms,
        #[serde(default)]
        host: Option<String>,
    },
    /// Confirms a suggestion (or any context): a new context with these rules, or the rules
    /// added to `into`.
    Confirm {
        name: String,
        #[serde(default)]
        mode: Option<Mode>,
        #[serde(default)]
        anchor: Option<String>,
        #[serde(default)]
        rules: Vec<NewRule>,
        #[serde(default)]
        into: Option<String>,
    },
    Rename {
        from: String,
        to: String,
    },
    SetMode {
        name: String,
        mode: Option<Mode>,
    },
    Merge {
        from: String,
        into: String,
    },
    /// Deletes a confirmed context (its rules and labels go with it).
    Remove {
        name: String,
    },
    /// Remembers a rejected suggestion.
    Reject {
        anchor: String,
    },
    AddRule {
        kind: RuleKind,
        pattern: String,
        #[serde(default)]
        context: Option<String>,
        #[serde(default)]
        activity: Option<Activity>,
        source: RuleSource,
    },
    RemoveRule {
        id: i64,
    },
    /// The model's answers, by item key (hashed with the store's salt before they are kept):
    /// `[[key, Answer], …]` ([`answers_value`]; carried as JSON so the request stays `Eq`).
    PutAnswers {
        model: String,
        answers: serde_json::Value,
    },
    ClearAnswers,
    Labels {
        from_ms: Ms,
        to_ms: Ms,
        #[serde(default)]
        host: Option<String>,
    },
    PutLabels {
        #[serde(default)]
        host: Option<String>,
        labels: Vec<Label>,
    },
    /// Turns the model on or off (`None`: just say).
    Model {
        #[serde(default)]
        enabled: Option<bool>,
    },
    /// A batch job's summary, kept for `status` (counts and times, never a title).
    JobDone {
        summary: serde_json::Value,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextsState {
    pub host: String,
    pub contexts: Vec<Context>,
    pub rules: Vec<Rule>,
    pub rejected: Vec<String>,
    pub answers: i64,
    pub model_enabled: bool,
    pub last_job: Option<serde_json::Value>,
}

impl ContextsRequest {
    /// Whether it reads events (the daemon flushes first).
    pub fn reads_events(&self) -> bool {
        matches!(self, ContextsRequest::Classify { .. })
    }
}

/// The answers as `PutAnswers` carries them.
pub fn answers_value(answers: &[(String, Answer)]) -> serde_json::Value {
    serde_json::to_value(answers).unwrap_or_default()
}

fn json(v: impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(|e| kudu_core::Error::Invalid(e.to_string()))
}

pub fn model_enabled(store: &Store) -> Result<bool> {
    Ok(store
        .setting::<bool>(SETTING_MODEL_ENABLED)?
        .unwrap_or(true))
}

/// Answers one request against `store`; `host` is the store's own host, for requests that
/// name none.
pub fn handle(store: &mut Store, host: &str, req: ContextsRequest) -> Result<serde_json::Value> {
    let context_id = |store: &Store, name: &str| -> Result<i64> {
        store
            .context_named(name)?
            .map(|c| c.id)
            .ok_or_else(|| kudu_core::Error::Invalid(format!("there is no context named {name:?}")))
    };
    match req {
        ContextsRequest::State => json(ContextsState {
            host: host.to_string(),
            contexts: store.contexts()?,
            rules: store.rules()?,
            rejected: store.rejections()?,
            answers: store.answer_count()?,
            model_enabled: model_enabled(store)?,
            last_job: store.setting(SETTING_LAST_JOB)?,
        }),
        ContextsRequest::Classify {
            from_ms,
            to_ms,
            host: h,
        } => {
            let segs = metrics::timeline(store, h.as_deref().unwrap_or(host), from_ms, to_ms)?;
            json(store.classify(&segs, &FsRepos::new())?)
        }
        ContextsRequest::Confirm {
            name,
            mode,
            anchor,
            rules,
            into,
        } => {
            let id = match &into {
                Some(target) => context_id(store, target)?,
                None => store.create_context(&name, mode, anchor.as_deref())?,
            };
            for r in &rules {
                store.add_rule(r.kind, &r.pattern, Some(id), None, RuleSource::Suggested)?;
            }
            json(serde_json::json!({ "context": id, "rules": rules.len() }))
        }
        ContextsRequest::Rename { from, to } => {
            store.rename_context(&from, &to)?;
            json(serde_json::json!({ "renamed": to }))
        }
        ContextsRequest::SetMode { name, mode } => {
            store.set_context_mode(&name, mode)?;
            json(serde_json::json!({ "mode": mode }))
        }
        ContextsRequest::Merge { from, into } => {
            store.merge_contexts(&from, &into)?;
            json(serde_json::json!({ "merged": from, "into": into }))
        }
        ContextsRequest::Remove { name } => {
            let (rules, labels) = store.delete_context(&name)?;
            json(serde_json::json!({ "rules": rules, "labels": labels }))
        }
        ContextsRequest::Reject { anchor } => {
            store.reject_suggestion(&anchor)?;
            json(serde_json::json!({ "rejected": anchor }))
        }
        ContextsRequest::AddRule {
            kind,
            pattern,
            context,
            activity,
            source,
        } => {
            let context = match context {
                Some(n) => Some(context_id(store, &n)?),
                None => None,
            };
            let id = store.add_rule(kind, &pattern, context, activity, source)?;
            json(serde_json::json!({ "rule": id }))
        }
        ContextsRequest::RemoveRule { id } => {
            json(serde_json::json!({ "removed": store.remove_rule(id)? }))
        }
        ContextsRequest::PutAnswers { model, answers } => {
            let answers: Vec<(String, Answer)> = serde_json::from_value(answers)
                .map_err(|e| kudu_core::Error::Invalid(format!("bad answers: {e}")))?;
            json(serde_json::json!({ "stored": store.put_answers(&answers, &model)? }))
        }
        ContextsRequest::ClearAnswers => {
            json(serde_json::json!({ "cleared": store.clear_answers()? }))
        }
        ContextsRequest::Labels {
            from_ms,
            to_ms,
            host: h,
        } => json(store.labels(h.as_deref().unwrap_or(host), from_ms, to_ms)?),
        ContextsRequest::PutLabels { host: h, labels } => json(serde_json::json!({
            "stored": store.put_labels(h.as_deref().unwrap_or(host), &labels)?
        })),
        ContextsRequest::Model { enabled } => {
            if let Some(on) = enabled {
                store.set_setting(SETTING_MODEL_ENABLED, &on)?;
            }
            json(serde_json::json!({ "enabled": model_enabled(store)? }))
        }
        ContextsRequest::JobDone { summary } => {
            store.set_setting(SETTING_LAST_JOB, &summary)?;
            json(serde_json::json!({ "kept": true }))
        }
    }
}
