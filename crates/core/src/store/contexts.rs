//! The store's side of contexts (I5): contexts, their rules, the model's cached answers, the
//! labels that are the answer key, and rejected suggestions. All of it lives in the encrypted
//! store, so export and wipe cover it (docs/CONTEXTS.md, "Privacy").
//!
//! The model's answers are kept under a salted SHA-256 of the item they are about, never the
//! item's text: deleting an hour of events leaves no title behind in the cache.

use super::Store;
use crate::contexts::{
    self, Activity, Answer, Answers, Classified, ClassifyInput, Context, Item, Mode, RepoResolver,
    Rule, RuleKind, RuleSource,
};
use crate::segments::Segment;
use crate::tools::Registry;
use crate::{Error, Ms, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The setting that holds the salt of the answers' keys (hex, created on first use).
pub const SETTING_ANSWER_SALT: &str = "answer_salt";

/// A label: the person's own answer for a span of time, the answer key of the eval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub start: Ms,
    pub end: Ms,
    /// The context's id; `None`: no context.
    pub context: Option<i64>,
    pub activity: Activity,
}

fn now_ms() -> Ms {
    super::now_ms()
}

fn invalid(e: impl std::fmt::Display) -> Error {
    Error::Invalid(e.to_string())
}

impl Store {
    pub fn contexts(&self) -> Result<Vec<Context>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, mode, anchor FROM contexts ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, mode, anchor) = row?;
            out.push(Context {
                id,
                name,
                mode: mode.as_deref().and_then(Mode::parse),
                anchor,
            });
        }
        Ok(out)
    }

    pub fn context_named(&self, name: &str) -> Result<Option<Context>> {
        Ok(self.contexts()?.into_iter().find(|c| c.name == name))
    }

    fn context_id(&self, name: &str) -> Result<i64> {
        self.context_named(name)?
            .map(|c| c.id)
            .ok_or_else(|| invalid(format!("there is no context named {name:?}")))
    }

    /// Creates a confirmed context. Fails if the name is taken.
    pub fn create_context(
        &self,
        name: &str,
        mode: Option<Mode>,
        anchor: Option<&str>,
    ) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            return Err(invalid("a context needs a name"));
        }
        if self.context_named(name)?.is_some() {
            return Err(invalid(format!("a context named {name:?} exists already")));
        }
        self.conn.execute(
            "INSERT INTO contexts (name, created_ms, mode, anchor) VALUES (?1, ?2, ?3, ?4)",
            params![name, now_ms(), mode.map(Mode::as_str), anchor],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_context(&self, from: &str, to: &str) -> Result<()> {
        let id = self.context_id(from)?;
        let to = to.trim();
        if to.is_empty() {
            return Err(invalid("a context needs a name"));
        }
        if to != from && self.context_named(to)?.is_some() {
            return Err(invalid(format!(
                "a context named {to:?} exists already; merge into it instead"
            )));
        }
        self.conn.execute(
            "UPDATE contexts SET name = ?1 WHERE id = ?2",
            params![to, id],
        )?;
        Ok(())
    }

    pub fn set_context_mode(&self, name: &str, mode: Option<Mode>) -> Result<()> {
        let id = self.context_id(name)?;
        self.conn.execute(
            "UPDATE contexts SET mode = ?1 WHERE id = ?2",
            params![mode.map(Mode::as_str), id],
        )?;
        Ok(())
    }

    /// Moves `from`'s rules and labels to `into`, then deletes `from`. One transaction.
    pub fn merge_contexts(&mut self, from: &str, into: &str) -> Result<()> {
        let (from_id, into_id) = (self.context_id(from)?, self.context_id(into)?);
        if from_id == into_id {
            return Err(invalid("a context can't be merged into itself"));
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE rules SET context_id = ?1 WHERE context_id = ?2",
            params![into_id, from_id],
        )?;
        tx.execute(
            "UPDATE labels SET context_id = ?1 WHERE context_id = ?2",
            params![into_id, from_id],
        )?;
        tx.execute("DELETE FROM contexts WHERE id = ?1", params![from_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a context, its rules and the labels that name it. Returns how many rules and
    /// labels went with it.
    pub fn delete_context(&mut self, name: &str) -> Result<(usize, usize)> {
        let id = self.context_id(name)?;
        let tx = self.conn.transaction()?;
        let rules: i64 = tx.query_row(
            "SELECT count(*) FROM rules WHERE context_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let labels: i64 = tx.query_row(
            "SELECT count(*) FROM labels WHERE context_id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        // Rules that also say an activity type keep it, without the context.
        tx.execute(
            "UPDATE rules SET context_id = NULL WHERE context_id = ?1 AND activity IS NOT NULL",
            params![id],
        )?;
        tx.execute("DELETE FROM contexts WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok((rules as usize, labels as usize))
    }

    pub fn rules(&self) -> Result<Vec<Rule>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, pattern, context_id, activity, source FROM rules ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, kind, pattern, context, activity, source) = row?;
            let (Some(kind), Some(source)) = (RuleKind::parse(&kind), RuleSource::parse(&source))
            else {
                continue;
            };
            out.push(Rule {
                id,
                kind,
                pattern,
                context,
                activity: activity.as_deref().and_then(Activity::parse),
                source,
            });
        }
        Ok(out)
    }

    /// Adds a rule, or sets what an existing rule with the same kind and pattern says (the
    /// fields given; the others stay). Returns its id.
    pub fn add_rule(
        &self,
        kind: RuleKind,
        pattern: &str,
        context: Option<i64>,
        activity: Option<Activity>,
        source: RuleSource,
    ) -> Result<i64> {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return Err(invalid("a rule needs a pattern"));
        }
        if context.is_none() && activity.is_none() {
            return Err(invalid(
                "a rule must say a context, an activity type, or both",
            ));
        }
        self.conn.execute(
            "INSERT INTO rules (kind, pattern, context_id, activity, source, created_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(kind, pattern) DO UPDATE SET
                context_id = COALESCE(excluded.context_id, context_id),
                activity = COALESCE(excluded.activity, activity)",
            params![
                kind.as_str(),
                pattern,
                context,
                activity.map(Activity::as_str),
                source.as_str(),
                now_ms()
            ],
        )?;
        Ok(self.conn.query_row(
            "SELECT id FROM rules WHERE kind = ?1 AND pattern = ?2",
            params![kind.as_str(), pattern],
            |r| r.get(0),
        )?)
    }

    /// Removes a rule; returns whether there was one.
    pub fn remove_rule(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM rules WHERE id = ?1", params![id])?
            > 0)
    }

    /// Adds a context rule by context name, creating the context if needed (I1's plumbing).
    pub fn add_context_rule(&self, context: &str, kind: RuleKind, pattern: &str) -> Result<i64> {
        let id = match self.context_named(context)? {
            Some(c) => c.id,
            None => self.create_context(context, None, None)?,
        };
        self.add_rule(kind, pattern, Some(id), None, RuleSource::User)
    }

    pub fn rejections(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT anchor FROM context_rejections ORDER BY anchor")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Remembers a rejected suggestion, so it isn't proposed again.
    pub fn reject_suggestion(&self, anchor: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO context_rejections (anchor, created_ms) VALUES (?1, ?2)
             ON CONFLICT(anchor) DO NOTHING",
            params![anchor, now_ms()],
        )?;
        Ok(())
    }

    /// Changes whenever a context is added, removed or renamed: a model's answer about which
    /// context an item is in holds only for the contexts it chose among.
    pub fn contexts_version(&self) -> Result<String> {
        let mut h = Sha256::new();
        for c in self.contexts()? {
            h.update(c.id.to_le_bytes());
            h.update(c.name.as_bytes());
            h.update([0]);
        }
        Ok(hex(&h.finalize()[..8]))
    }

    /// The salt of the answers' keys, made on first use. It lives in this store only, so a
    /// wipe ends it.
    fn answer_salt(&self) -> Result<Vec<u8>> {
        if let Some(hexed) = self.setting::<String>(SETTING_ANSWER_SALT)? {
            return unhex(&hexed).ok_or_else(|| invalid("the answer salt is corrupt"));
        }
        let mut salt = vec![0u8; 16];
        getrandom::fill(&mut salt).map_err(|e| Error::KeyStore(e.to_string()))?;
        self.set_setting(SETTING_ANSWER_SALT, &hex(&salt))?;
        Ok(salt)
    }

    fn answer_key(salt: &[u8], item_key: &str) -> Vec<u8> {
        let mut h = Sha256::new();
        h.update(salt);
        h.update(item_key.as_bytes());
        h.finalize().to_vec()
    }

    /// The cached answers about these items that apply now. An answer about which context
    /// holds only while the contexts are those it chose among; its activity type always holds.
    pub fn answers_for<'a>(&self, items: impl IntoIterator<Item = &'a Item>) -> Result<Answers> {
        let salt = self.answer_salt()?;
        let version = self.contexts_version()?;
        let mut out = Answers::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT context_asked, context_id, contexts_version, p_context, activity, p_activity
             FROM model_answers WHERE key = ?1",
        )?;
        for item in items {
            let key = item.key();
            if out.contains_key(&key) {
                continue;
            }
            let row = stmt
                .query_row(params![Self::answer_key(&salt, &key)], |r| {
                    Ok((
                        r.get::<_, bool>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, f64>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, f64>(5)?,
                    ))
                })
                .optional()?;
            if let Some((asked, context, v, p_context, activity, p_activity)) = row {
                let current = asked && v.as_deref() == Some(version.as_str());
                out.insert(
                    key,
                    Answer {
                        context: current.then_some(context),
                        p_context: p_context as f32,
                        activity: activity.as_deref().and_then(Activity::parse),
                        p_activity: p_activity as f32,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Stores the model's answers, by item key text (hashed here). An answer that leaves a
    /// field unasked keeps what an earlier answer said there. Returns how many were stored.
    pub fn put_answers(&mut self, answers: &[(String, Answer)], model: &str) -> Result<usize> {
        let salt = self.answer_salt()?;
        let version = self.contexts_version()?;
        let ids: Vec<i64> = self.contexts()?.iter().map(|c| c.id).collect();
        let tx = self.conn.transaction()?;
        for (key, a) in answers {
            if let Some(Some(id)) = a.context {
                if !ids.contains(&id) {
                    return Err(invalid(format!(
                        "an answer names context {id}, which is gone"
                    )));
                }
            }
            tx.execute(
                "INSERT INTO model_answers
                    (key, context_asked, context_id, contexts_version, p_context, activity,
                     p_activity, model, created_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(key) DO UPDATE SET
                    context_asked = CASE WHEN excluded.context_asked THEN 1 ELSE context_asked END,
                    context_id = CASE WHEN excluded.context_asked THEN excluded.context_id ELSE context_id END,
                    contexts_version = CASE WHEN excluded.context_asked THEN excluded.contexts_version ELSE contexts_version END,
                    p_context = CASE WHEN excluded.context_asked THEN excluded.p_context ELSE p_context END,
                    activity = COALESCE(excluded.activity, activity),
                    p_activity = CASE WHEN excluded.activity IS NOT NULL THEN excluded.p_activity ELSE p_activity END,
                    model = excluded.model,
                    created_ms = excluded.created_ms",
                params![
                    Self::answer_key(&salt, key),
                    a.context.is_some(),
                    a.context.flatten(),
                    a.context.is_some().then_some(version.as_str()),
                    a.p_context as f64,
                    a.activity.map(Activity::as_str),
                    a.p_activity as f64,
                    model,
                    now_ms()
                ],
            )?;
        }
        tx.commit()?;
        Ok(answers.len())
    }

    /// How many answers the cache holds.
    pub fn answer_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT count(*) FROM model_answers", [], |r| r.get(0))?)
    }

    /// Forgets every cached answer (`model reset`): the next job asks again.
    pub fn clear_answers(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM model_answers", [])?)
    }

    /// A timeline's stretches with their contexts and activity types: the confirmed rules, the
    /// shipped tables and the cached answers (the model never runs here).
    pub fn classify(&self, segs: &[Segment], repos: &dyn RepoResolver) -> Result<Vec<Classified>> {
        let stretches = contexts::stretches(segs);
        let rules = self.rules()?;
        let have_contexts = !self.contexts()?.is_empty();
        let answers = self.answers_for(stretches.iter().map(|s| &s.item))?;
        Ok(contexts::classify(
            stretches,
            &ClassifyInput {
                rules: &rules,
                answers: &answers,
                repos,
                registry: Registry::builtin(),
                have_contexts,
            },
        ))
    }

    /// The labels of `host` that overlap `[from, to)`, in time order.
    pub fn labels(&self, host: &str, from: Ms, to: Ms) -> Result<Vec<Label>> {
        let mut stmt = self.conn.prepare(
            "SELECT start_ms, end_ms, context_id, activity FROM labels
             WHERE host = ?1 AND start_ms < ?3 AND end_ms > ?2 ORDER BY start_ms",
        )?;
        let rows = stmt.query_map(params![host, from, to], |r| {
            Ok((
                r.get::<_, Ms>(0)?,
                r.get::<_, Ms>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (start, end, context, activity) = row?;
            if let Some(activity) = Activity::parse(&activity) {
                out.push(Label {
                    start,
                    end,
                    context,
                    activity,
                });
            }
        }
        Ok(out)
    }

    /// Stores labels for `host`. Each replaces the labels it overlaps (labelling a stretch
    /// again changes its answer). One transaction.
    pub fn put_labels(&mut self, host: &str, labels: &[Label]) -> Result<usize> {
        let ids: Vec<i64> = self.contexts()?.iter().map(|c| c.id).collect();
        let tx = self.conn.transaction()?;
        for l in labels {
            if l.end <= l.start {
                return Err(invalid("a label ends before it starts"));
            }
            if l.context.is_some_and(|c| !ids.contains(&c)) {
                return Err(invalid("a label names a context that doesn't exist"));
            }
            tx.execute(
                "DELETE FROM labels WHERE host = ?1 AND start_ms < ?3 AND end_ms > ?2",
                params![host, l.start, l.end],
            )?;
            tx.execute(
                "INSERT INTO labels (host, start_ms, end_ms, context_id, activity, created_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    host,
                    l.start,
                    l.end,
                    l.context,
                    l.activity.as_str(),
                    now_ms()
                ],
            )?;
        }
        tx.commit()?;
        Ok(labels.len())
    }

    /// Writes the contexts' part of an export: everything below, as JSON fields.
    pub(super) fn export_contexts(&self, out: &mut dyn std::io::Write) -> Result<()> {
        write!(out, ",\"contexts\":")?;
        serde_json::to_writer(&mut *out, &self.contexts()?)?;
        write!(out, ",\"rules\":")?;
        serde_json::to_writer(&mut *out, &self.rules()?)?;
        write!(out, ",\"context_rejections\":")?;
        serde_json::to_writer(&mut *out, &self.rejections()?)?;
        let labels: Vec<serde_json::Value> = {
            let mut stmt = self.conn.prepare(
                "SELECT host, start_ms, end_ms, context_id, activity FROM labels ORDER BY id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(serde_json::json!({
                    "host": r.get::<_, String>(0)?,
                    "start": r.get::<_, Ms>(1)?,
                    "end": r.get::<_, Ms>(2)?,
                    "context": r.get::<_, Option<i64>>(3)?,
                    "activity": r.get::<_, String>(4)?,
                }))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        write!(out, ",\"labels\":")?;
        serde_json::to_writer(&mut *out, &labels)?;
        let answers: Vec<serde_json::Value> = {
            let mut stmt = self.conn.prepare(
                "SELECT key, context_asked, context_id, p_context, activity, p_activity, model
                 FROM model_answers ORDER BY key",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(serde_json::json!({
                    "key": hex(&r.get::<_, Vec<u8>>(0)?),
                    "context_asked": r.get::<_, bool>(1)?,
                    "context": r.get::<_, Option<i64>>(2)?,
                    "p_context": r.get::<_, f64>(3)?,
                    "activity": r.get::<_, Option<String>>(4)?,
                    "p_activity": r.get::<_, f64>(5)?,
                    "model": r.get::<_, String>(6)?,
                }))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        write!(out, ",\"model_answers\":")?;
        serde_json::to_writer(&mut *out, &answers)?;
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}
