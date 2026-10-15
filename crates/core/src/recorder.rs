//! The recorder: what the daemon calls. Each signal goes through the privacy rules, then the
//! heartbeat merge; `flush()` writes the batch. Pause, delete and retention live here because
//! they must also reach the events still in memory.

use crate::heartbeat::{Engine, EngineConfig, EngineStats, Outcome};
use crate::model::EventData;
use crate::privacy::{normalize_app_id, Policy};
use crate::store::{DeleteReport, Store};
use crate::time::DAY_MS;
use crate::{Error, Ms, Result};
use kudu_capture::{BucketRef, Heartbeat, Signal, SystemSignal};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const SETTING_PAUSE: &str = "pause";
pub const SETTING_EXCLUDED_APPS: &str = "excluded_apps";
pub const SETTING_EXCLUDED_DOMAINS: &str = "excluded_domains";
pub const SETTING_RETENTION_DAYS: &str = "retention_days";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PauseState {
    pub since_ms: Ms,
    /// Resume automatically at this instant; `None` pauses until `resume()`.
    pub until_ms: Option<Ms>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecorderStats {
    pub flushes: u64,
    pub rows_written: u64,
    pub dropped_paused: u64,
    pub invalid: u64,
}

pub struct Recorder {
    store: Store,
    engine: Engine,
    policy: Policy,
    pause: Option<PauseState>,
    pub stats: RecorderStats,
}

impl Recorder {
    pub fn new(store: Store) -> Result<Recorder> {
        Recorder::with_config(store, EngineConfig::default())
    }

    pub fn with_config(store: Store, cfg: EngineConfig) -> Result<Recorder> {
        let policy = load_policy(&store)?;
        let pause = store.setting(SETTING_PAUSE)?;
        Ok(Recorder {
            store,
            engine: Engine::new(cfg),
            policy,
            pause,
            stats: RecorderStats::default(),
        })
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The store, to change what isn't events: contexts, rules, the model's answers, labels
    /// (I5). Events only ever go through the heartbeat engine.
    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn engine_stats(&self) -> EngineStats {
        self.engine.stats
    }

    /// Whether the host is locked, and whether it is asleep, as the core last heard.
    pub fn host_state(&self) -> (bool, bool) {
        (self.engine.is_locked(), self.engine.is_asleep())
    }

    /// Events waiting for the next flush.
    pub fn pending(&self) -> usize {
        self.engine.pending()
    }

    pub fn signal(&mut self, s: &Signal) -> Result<()> {
        match s {
            Signal::Heartbeat(hb) => self.heartbeat(hb).map(|_| ()),
            Signal::System(sys) => self.system(sys),
        }
    }

    pub fn heartbeat(&mut self, hb: &Heartbeat) -> Result<Outcome> {
        self.heartbeat_traced(hb).map(|(outcome, _)| outcome)
    }

    /// Like [`Recorder::heartbeat`], and also returns the data as it is kept, after the privacy
    /// rules (`None` when the heartbeat was dropped). `kudu probe` shows exactly this, never
    /// the raw observation.
    pub fn heartbeat_traced(&mut self, hb: &Heartbeat) -> Result<(Outcome, Option<EventData>)> {
        if hb.obs.kind() != hb.bucket.kind {
            self.stats.invalid += 1;
            return Err(Error::Invalid(format!(
                "a {} observation sent to a {} bucket",
                hb.obs.kind().as_str(),
                hb.bucket.kind.as_str()
            )));
        }
        if self.paused_at(hb.ts)? {
            self.stats.dropped_paused += 1;
            return Ok((Outcome::Dropped, None));
        }
        if !self.engine.accepts_heartbeats() {
            // Locked or asleep: nothing is recorded, so the observation isn't even read.
            return Ok((self.engine.drop_heartbeat(), None));
        }
        let bucket = normalize_bucket(&hb.bucket);
        let data = self.policy.sanitize(&hb.obs);
        let outcome = self.engine.heartbeat(&bucket, hb.ts, data.clone());
        Ok((outcome, Some(data)))
    }

    pub fn system(&mut self, s: &SystemSignal) -> Result<()> {
        if self.paused_at(s.ts)? {
            // Nothing is recorded while paused, but lock and sleep state must stay true.
            self.engine.note_transition(&s.bucket, s.transition);
            return Ok(());
        }
        self.engine.system(&s.bucket, s.ts, s.transition);
        Ok(())
    }

    /// Called about once a second by the daemon: keeps a lock interval current.
    pub fn tick(&mut self, now: Ms) -> Result<()> {
        if !self.paused_at(now)? {
            self.engine.tick(now);
        }
        Ok(())
    }

    /// Writes every new or changed event in one transaction.
    pub fn flush(&mut self) -> Result<usize> {
        let store = &mut self.store;
        let n = self.engine.flush_with(|writes| store.write_batch(writes))?;
        if n > 0 {
            self.stats.flushes += 1;
            self.stats.rows_written += n as u64;
        }
        Ok(n)
    }

    /// Whether capture is paused at `ts`; resumes automatically when a timed pause ends.
    fn paused_at(&mut self, ts: Ms) -> Result<bool> {
        match self.pause {
            None => Ok(false),
            Some(PauseState {
                until_ms: Some(until),
                ..
            }) if ts >= until => {
                self.resume(until)?;
                Ok(false)
            }
            Some(_) => Ok(true),
        }
    }

    pub fn paused(&self) -> Option<PauseState> {
        self.pause
    }

    /// Stops recording. Open events close at `now`; nothing is kept until `resume` (or until
    /// `until`). The pause is saved, so it survives a restart.
    pub fn pause(&mut self, now: Ms, until: Option<Ms>) -> Result<()> {
        self.engine.close_all(now, false);
        self.flush()?;
        let state = PauseState {
            since_ms: now,
            until_ms: until,
        };
        self.store.set_setting(SETTING_PAUSE, &state)?;
        self.pause = Some(state);
        Ok(())
    }

    pub fn resume(&mut self, now: Ms) -> Result<()> {
        if self.pause.take().is_some() {
            self.store.remove_setting(SETTING_PAUSE)?;
            self.engine.reopen_system(now);
        }
        Ok(())
    }

    /// Deletes everything inside `[from, to]`, including events still in memory.
    pub fn delete_range(&mut self, from: Ms, to: Ms, now: Ms) -> Result<DeleteReport> {
        self.engine.close_all(now, false);
        self.flush()?;
        self.engine.forget_open();
        let report = self.store.delete_range(from, to)?;
        if self.pause.is_none() {
            self.engine.reopen_system(now);
        }
        Ok(report)
    }

    pub fn delete_last(&mut self, span_ms: Ms, now: Ms) -> Result<DeleteReport> {
        self.delete_range(now - span_ms, now, now)
    }

    pub fn retention_days(&self) -> Result<Option<u32>> {
        self.store.setting(SETTING_RETENTION_DAYS)
    }

    pub fn set_retention_days(&mut self, days: Option<u32>) -> Result<()> {
        match days {
            Some(0) => Err(Error::Invalid("retention must be at least one day".into())),
            Some(d) => self.store.set_setting(SETTING_RETENTION_DAYS, &d),
            None => self.store.remove_setting(SETTING_RETENTION_DAYS),
        }
    }

    /// Deletes everything older than the retention period, if one is set.
    pub fn apply_retention(&mut self, now: Ms) -> Result<Option<DeleteReport>> {
        let Some(days) = self.retention_days()? else {
            return Ok(None);
        };
        self.flush()?;
        Ok(Some(self.store.prune_before(now - days as Ms * DAY_MS)?))
    }

    /// Replaces the user's own exclusions (on top of the defaults). Applies to new heartbeats;
    /// open events close so nothing observed under the old rules merges with the new.
    pub fn set_user_exclusions(
        &mut self,
        apps: &[String],
        domains: &[String],
        now: Ms,
    ) -> Result<()> {
        self.store.set_setting(SETTING_EXCLUDED_APPS, &apps)?;
        self.store.set_setting(SETTING_EXCLUDED_DOMAINS, &domains)?;
        self.policy = Policy::new(apps, domains);
        self.engine.close_all(now, true);
        self.flush()?;
        Ok(())
    }

    /// Flushes and hands back the store.
    pub fn into_store(mut self) -> Result<Store> {
        self.flush()?;
        Ok(self.store)
    }
}

fn load_policy(store: &Store) -> Result<Policy> {
    let apps: Vec<String> = store.setting(SETTING_EXCLUDED_APPS)?.unwrap_or_default();
    let domains: Vec<String> = store.setting(SETTING_EXCLUDED_DOMAINS)?.unwrap_or_default();
    Ok(Policy::new(&apps, &domains))
}

/// Browser buckets name their browser by app id, normalised like every app id.
fn normalize_bucket(b: &BucketRef) -> Cow<'_, BucketRef> {
    match &b.app {
        Some(app) if *app != normalize_app_id(app) => Cow::Owned(BucketRef {
            app: Some(normalize_app_id(app)),
            ..b.clone()
        }),
        _ => Cow::Borrowed(b),
    }
}
