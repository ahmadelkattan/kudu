//! The heartbeat merge: turns a stream of observations into events. Pure state, no I/O; the
//! [`crate::recorder::Recorder`] applies privacy first and writes what this produces.
//! The rules are in `docs/EVENTS.md#the-heartbeat-api`.

use crate::model::{Event, EventData};
use crate::Ms;
use kudu_capture::{BucketKind, BucketRef, SystemTransition};
use std::collections::HashMap;

pub const DEFAULT_PULSE_MS: Ms = 5_000;
pub const DEFAULT_JITTER_MS: Ms = 1_000;
/// No stored event is longer than this: longer ones are cut into contiguous pieces with the
/// same data. Range queries rely on it, and the schema enforces it.
pub const MAX_EVENT_MS: Ms = 3_600_000;
/// The watcher name the core uses for markers it records itself (detected clock jumps).
pub const CORE_WATCHER: &str = "core";
/// A window's or tab's new title starts a new event only once it has held this long, when the
/// title changed less than this long before. Faster title-only changes (a spinner, a progress
/// count) fold into the open event. See `docs/EVENTS.md#title-churn`.
pub const TITLE_SETTLE_MS: Ms = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    pub pulse_ms: Ms,
    pub jitter_ms: Ms,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            pulse_ms: DEFAULT_PULSE_MS,
            jitter_ms: DEFAULT_JITTER_MS,
        }
    }
}

/// What happened to one heartbeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The first heartbeat of a bucket opened an event.
    Started,
    /// Same data within the pulse: the open event grew.
    Extended,
    /// Different data: the open event closed at this instant and a new one opened.
    Changed,
    /// Longer than the pulse since the last heartbeat: the old event closed where it was.
    Gap,
    /// The timestamp went backwards: the old event closed and a new one opened.
    ClockBack,
    /// The host is locked or asleep: nothing is recorded.
    Dropped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EngineStats {
    pub heartbeats: u64,
    pub extended: u64,
    pub started: u64,
    pub gaps: u64,
    pub clock_back: u64,
    pub dropped_locked: u64,
    /// Title-only changes folded into the open event (title churn).
    pub folded: u64,
}

/// One event to insert (no `row_id` yet) or update (`row_id` set), in creation order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    pub seq: u64,
    pub bucket: BucketRef,
    pub row_id: Option<i64>,
    pub event: Event,
    still_open: bool,
}

#[derive(Clone, Debug)]
struct Open {
    seq: u64,
    bucket: BucketRef,
    row_id: Option<i64>,
    event: Event,
    dirty: bool,
    /// A title seen since the last title change that differs from the event's own and hasn't
    /// settled yet (title churn).
    pending_title: Option<String>,
    /// When the title last changed in this bucket (the event's start until it does).
    title_changed_at: Ms,
    /// The event began with a title-only change. Only then is a quick next title churn: an
    /// event that began with a new page, document or app takes its first title at once (a page
    /// loads, then its title arrives).
    opened_by_title: bool,
}

impl Open {
    fn needs_write(&self) -> bool {
        self.dirty || self.row_id.is_none()
    }

    fn write(&self, still_open: bool) -> Write {
        Write {
            seq: self.seq,
            bucket: self.bucket.clone(),
            row_id: self.row_id,
            event: self.event.clone(),
            still_open,
        }
    }

    /// Extends the end to `ts` if `end < ts <= end + pulse`.
    fn extend_within(&mut self, ts: Ms, pulse: Ms) {
        if ts > self.event.end && ts - self.event.end <= pulse {
            self.event.end = ts;
            self.dirty = true;
        }
    }
}

enum Decision {
    Start,
    Back {
        end: Ms,
    },
    Gap,
    Extend(Ms),
    Change(Ms),
    /// A title-only change while the title is still changing: the event extends and keeps its
    /// title; the new one waits to settle.
    Fold(Ms),
    /// The waiting title held for `TITLE_SETTLE_MS`: the event ends where it began, and a new
    /// one starts there.
    Settle {
        ts: Ms,
        at: Ms,
    },
}

/// The title of window and browser data, the only kinds whose title can churn.
fn title_of(d: &EventData) -> Option<&str> {
    match d {
        EventData::Window { title, .. } | EventData::Browser { title, .. } => Some(title),
        _ => None,
    }
}

/// Whether `a` and `b` are the same window or tab (same app, document, URL and flags) and
/// differ only by their title.
fn only_title_differs(a: &EventData, b: &EventData) -> bool {
    match (a, b) {
        (
            EventData::Window {
                app_id,
                title,
                doc,
                url,
                domain,
                edited,
                untitled,
            },
            EventData::Window {
                app_id: app_id2,
                title: title2,
                doc: doc2,
                url: url2,
                domain: domain2,
                edited: edited2,
                untitled: untitled2,
            },
        ) => {
            title != title2
                && app_id == app_id2
                && doc == doc2
                && url == url2
                && domain == domain2
                && edited == edited2
                && untitled == untitled2
        }
        (
            EventData::Browser { url, domain, title },
            EventData::Browser {
                url: url2,
                domain: domain2,
                title: title2,
            },
        ) => title != title2 && url == url2 && domain == domain2,
        _ => false,
    }
}

/// Open events per bucket, plus the host's lock and sleep state.
pub struct Engine {
    cfg: EngineConfig,
    open: HashMap<BucketRef, Open>,
    locked: bool,
    asleep: bool,
    locked_ev: Option<Open>,
    asleep_ev: Option<Open>,
    system_bucket: Option<BucketRef>,
    closed: Vec<Open>,
    next_seq: u64,
    last_jump_marker: Option<Ms>,
    pub stats: EngineStats,
}

impl Engine {
    pub fn new(cfg: EngineConfig) -> Self {
        Engine {
            cfg,
            open: HashMap::new(),
            locked: false,
            asleep: false,
            locked_ev: None,
            asleep_ev: None,
            system_bucket: None,
            closed: Vec::new(),
            next_seq: 0,
            last_jump_marker: None,
            stats: EngineStats::default(),
        }
    }

    pub fn config(&self) -> EngineConfig {
        self.cfg
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    pub fn is_asleep(&self) -> bool {
        self.asleep
    }

    fn new_open(&mut self, bucket: BucketRef, start: Ms, data: EventData) -> Open {
        let seq = self.next_seq;
        self.next_seq += 1;
        Open {
            seq,
            bucket,
            row_id: None,
            event: Event {
                start,
                end: start,
                data,
            },
            dirty: true,
            pending_title: None,
            title_changed_at: start,
            opened_by_title: false,
        }
    }

    /// Moves a finished event to the write queue, cut into pieces of at most `MAX_EVENT_MS`.
    fn close(&mut self, mut o: Open) {
        while o.event.end - o.event.start > MAX_EVENT_MS {
            let cut = o.event.start + MAX_EVENT_MS;
            let rest_end = o.event.end;
            o.event.end = cut;
            o.dirty = true;
            let rest = self.new_open(o.bucket.clone(), cut, o.event.data.clone());
            let head = std::mem::replace(&mut o, rest);
            self.closed.push(head);
            o.event.end = rest_end;
        }
        if o.needs_write() {
            self.closed.push(o);
        }
    }

    /// Cuts an open event that has grown past `MAX_EVENT_MS`; the open part continues.
    fn cut_if_long(&mut self, bucket: &BucketRef) {
        loop {
            let Some(o) = self.open.get(bucket) else {
                return;
            };
            if o.event.end - o.event.start <= MAX_EVENT_MS {
                return;
            }
            let mut head = self.open.remove(bucket).expect("checked above");
            let cut = head.event.start + MAX_EVENT_MS;
            let mut rest = self.new_open(bucket.clone(), cut, head.event.data.clone());
            rest.event.end = head.event.end;
            rest.pending_title = head.pending_title.take();
            rest.title_changed_at = head.title_changed_at.max(cut);
            rest.opened_by_title = head.opened_by_title;
            head.event.end = cut;
            head.dirty = true;
            self.closed.push(head);
            self.open.insert(bucket.clone(), rest);
        }
    }

    /// Whether a heartbeat now would be recorded (the host is neither locked nor asleep).
    pub fn accepts_heartbeats(&self) -> bool {
        !(self.locked || self.asleep)
    }

    /// Counts a heartbeat that arrived while locked or asleep, without looking at it.
    pub fn drop_heartbeat(&mut self) -> Outcome {
        self.stats.heartbeats += 1;
        self.stats.dropped_locked += 1;
        Outcome::Dropped
    }

    /// Applies one heartbeat whose observation has already been through the privacy rules.
    pub fn heartbeat(&mut self, bucket: &BucketRef, ts: Ms, data: EventData) -> Outcome {
        self.stats.heartbeats += 1;
        if self.locked || self.asleep {
            self.stats.dropped_locked += 1;
            return Outcome::Dropped;
        }
        let EngineConfig {
            pulse_ms,
            jitter_ms,
        } = self.cfg;
        let decision = match self.open.get(bucket) {
            None => Decision::Start,
            Some(l) => {
                let end = l.event.end;
                if ts < end - jitter_ms {
                    Decision::Back { end }
                } else {
                    let ts = ts.max(end);
                    if ts - end > pulse_ms {
                        Decision::Gap
                    } else if l.event.data == data {
                        Decision::Extend(ts)
                    } else if only_title_differs(&l.event.data, &data) {
                        let title = title_of(&data).unwrap_or_default();
                        let since = ts - l.title_changed_at;
                        match l.pending_title.as_deref() {
                            // The waiting title again: it settles once it has held long enough.
                            Some(p) if p == title => {
                                if since >= TITLE_SETTLE_MS {
                                    Decision::Settle {
                                        ts,
                                        at: l.title_changed_at.max(l.event.start),
                                    }
                                } else {
                                    Decision::Extend(ts)
                                }
                            }
                            // A change after a title that held: a real change, at once.
                            None if since >= TITLE_SETTLE_MS => Decision::Change(ts),
                            // The first title of a page, document or app that just began: at
                            // once too.
                            None if !l.opened_by_title && l.title_changed_at == l.event.start => {
                                Decision::Change(ts)
                            }
                            // Another change while the title is still changing.
                            _ => Decision::Fold(ts),
                        }
                    } else {
                        Decision::Change(ts)
                    }
                }
            }
        };
        match decision {
            Decision::Start => {
                self.stats.started += 1;
                let o = self.new_open(bucket.clone(), ts, data);
                self.open.insert(bucket.clone(), o);
                Outcome::Started
            }
            Decision::Extend(ts) => {
                let l = self.open.get_mut(bucket).expect("decided on an open event");
                if ts > l.event.end {
                    l.event.end = ts;
                    l.dirty = true;
                }
                if l.event.data == data && l.pending_title.take().is_some() {
                    // Back to the event's own title before the other one settled.
                    l.title_changed_at = ts;
                }
                self.stats.extended += 1;
                self.cut_if_long(bucket);
                Outcome::Extended
            }
            Decision::Fold(ts) => {
                let l = self.open.get_mut(bucket).expect("decided on an open event");
                if ts > l.event.end {
                    l.event.end = ts;
                    l.dirty = true;
                }
                l.pending_title = title_of(&data).map(str::to_string);
                l.title_changed_at = ts;
                self.stats.extended += 1;
                self.stats.folded += 1;
                self.cut_if_long(bucket);
                Outcome::Extended
            }
            Decision::Settle { ts, at } => {
                let mut l = self.open.remove(bucket).expect("decided on an open event");
                if at <= l.event.start && l.row_id.is_none() {
                    // The event holds nothing before the new title (an hour's cut fell on the
                    // change) and isn't written yet: it takes the new title rather than leave
                    // an empty event. (A written row keeps its data: the store only moves an
                    // event's ends, so a written one is split below, at its start.)
                    l.event.data = data;
                    l.event.end = l.event.end.max(ts);
                    l.pending_title = None;
                    l.opened_by_title = true;
                    l.dirty = true;
                    self.open.insert(bucket.clone(), l);
                    return Outcome::Changed;
                }
                if l.event.end != at {
                    l.event.end = at;
                    l.dirty = true;
                }
                self.close(l);
                let mut o = self.new_open(bucket.clone(), at, data);
                o.event.end = ts;
                o.opened_by_title = true;
                self.open.insert(bucket.clone(), o);
                self.cut_if_long(bucket);
                Outcome::Changed
            }
            Decision::Change(ts) => {
                let mut l = self.open.remove(bucket).expect("decided on an open event");
                if ts > l.event.end {
                    l.event.end = ts;
                    l.dirty = true;
                }
                let by_title = only_title_differs(&l.event.data, &data);
                self.close(l);
                let mut o = self.new_open(bucket.clone(), ts, data);
                o.opened_by_title = by_title;
                self.open.insert(bucket.clone(), o);
                Outcome::Changed
            }
            Decision::Gap => {
                self.stats.gaps += 1;
                let l = self.open.remove(bucket).expect("decided on an open event");
                self.close(l);
                let o = self.new_open(bucket.clone(), ts, data);
                self.open.insert(bucket.clone(), o);
                Outcome::Gap
            }
            Decision::Back { end } => {
                self.stats.clock_back += 1;
                let l = self.open.remove(bucket).expect("decided on an open event");
                self.close(l);
                self.mark_detected_jump(&bucket.host, ts, ts - end);
                let o = self.new_open(bucket.clone(), ts, data);
                self.open.insert(bucket.clone(), o);
                Outcome::ClockBack
            }
        }
    }

    /// Several buckets see the same backward jump; record one marker for it.
    fn mark_detected_jump(&mut self, host: &str, ts: Ms, delta: Ms) {
        if self
            .last_jump_marker
            .is_some_and(|m| (m - ts).abs() <= self.cfg.pulse_ms)
        {
            return;
        }
        self.last_jump_marker = Some(ts);
        let bucket = BucketRef::new(BucketKind::System, CORE_WATCHER, host);
        let o = self.new_open(bucket, ts, EventData::ClockJump { delta_ms: delta });
        self.close(o);
    }

    /// Closes every open heartbeat event, extending it to `ts` when within the pulse.
    fn close_heartbeats(&mut self, ts: Option<Ms>) {
        let pulse = self.cfg.pulse_ms;
        let mut open: Vec<Open> = self.open.drain().map(|(_, o)| o).collect();
        open.sort_by_key(|o| o.seq);
        for mut o in open {
            if let Some(ts) = ts {
                o.extend_within(ts, pulse);
            }
            self.close(o);
        }
    }

    /// Applies a lock, sleep or clock-jump transition.
    pub fn system(&mut self, bucket: &BucketRef, ts: Ms, t: SystemTransition) {
        self.system_bucket = Some(bucket.clone());
        match t {
            SystemTransition::Lock if !self.locked => {
                self.close_heartbeats(Some(ts));
                self.locked = true;
                self.locked_ev = Some(self.new_open(bucket.clone(), ts, EventData::Locked));
            }
            SystemTransition::Sleep if !self.asleep => {
                self.close_heartbeats(Some(ts));
                self.asleep = true;
                self.asleep_ev = Some(self.new_open(bucket.clone(), ts, EventData::Asleep));
            }
            SystemTransition::Unlock if self.locked => {
                self.locked = false;
                if let Some(mut e) = self.locked_ev.take() {
                    if ts > e.event.end {
                        e.event.end = ts;
                        e.dirty = true;
                    }
                    self.close(e);
                }
            }
            SystemTransition::Wake if self.asleep => {
                self.asleep = false;
                if let Some(mut e) = self.asleep_ev.take() {
                    if ts > e.event.end {
                        e.event.end = ts;
                        e.dirty = true;
                    }
                    self.close(e);
                }
            }
            SystemTransition::ClockJump { delta_ms } => {
                self.close_heartbeats(Some(ts));
                self.last_jump_marker = Some(ts);
                let o = self.new_open(bucket.clone(), ts, EventData::ClockJump { delta_ms });
                self.close(o);
            }
            // A second Lock, or Unlock without Lock, and so on: nothing changes.
            _ => {}
        }
    }

    /// Tracks lock and sleep state without recording anything (used while paused).
    pub fn note_transition(&mut self, bucket: &BucketRef, t: SystemTransition) {
        self.system_bucket = Some(bucket.clone());
        match t {
            SystemTransition::Lock => self.locked = true,
            SystemTransition::Unlock => self.locked = false,
            SystemTransition::Sleep => self.asleep = true,
            SystemTransition::Wake => self.asleep = false,
            SystemTransition::ClockJump { .. } => {}
        }
    }

    /// Extends open lock and sleep intervals to `now`, so a crash while locked loses at most
    /// the unflushed batch.
    pub fn tick(&mut self, now: Ms) {
        for locked in [true, false] {
            let slot = if locked {
                &mut self.locked_ev
            } else {
                &mut self.asleep_ev
            };
            let Some(mut e) = slot.take() else { continue };
            if now > e.event.end {
                e.event.end = now;
                e.dirty = true;
            }
            while e.event.end - e.event.start > MAX_EVENT_MS {
                let cut = e.event.start + MAX_EVENT_MS;
                let end = e.event.end;
                e.event.end = cut;
                e.dirty = true;
                let mut rest = self.new_open(e.bucket.clone(), cut, e.event.data.clone());
                rest.event.end = end;
                self.closed.push(std::mem::replace(&mut e, rest));
            }
            *(if locked {
                &mut self.locked_ev
            } else {
                &mut self.asleep_ev
            }) = Some(e);
        }
    }

    /// Closes everything that is open, extending heartbeat events to `ts` when within the
    /// pulse and lock/sleep intervals to `ts`. Lock and sleep *state* is kept; if `reopen`,
    /// a fresh interval starts at `ts` for a host that is still locked or asleep.
    pub fn close_all(&mut self, ts: Ms, reopen: bool) {
        self.close_heartbeats(Some(ts));
        for slot in [0, 1] {
            let ev = if slot == 0 {
                self.locked_ev.take()
            } else {
                self.asleep_ev.take()
            };
            if let Some(mut e) = ev {
                if ts > e.event.end {
                    e.event.end = ts;
                    e.dirty = true;
                }
                self.close(e);
            }
        }
        if reopen {
            self.reopen_system(ts);
        }
    }

    /// Starts lock/sleep intervals at `ts` for a host that is locked or asleep but has none
    /// open (after a pause, or after `close_all`).
    pub fn reopen_system(&mut self, ts: Ms) {
        let Some(bucket) = self.system_bucket.clone() else {
            return;
        };
        if self.locked && self.locked_ev.is_none() {
            self.locked_ev = Some(self.new_open(bucket.clone(), ts, EventData::Locked));
        }
        if self.asleep && self.asleep_ev.is_none() {
            self.asleep_ev = Some(self.new_open(bucket, ts, EventData::Asleep));
        }
    }

    /// Forgets open events without writing them. Call only after a flush.
    pub(crate) fn forget_open(&mut self) {
        self.open.clear();
        self.locked_ev = None;
        self.asleep_ev = None;
    }

    /// The number of events waiting to be written.
    pub fn pending(&self) -> usize {
        self.closed.len() + self.opens().filter(|o| o.needs_write()).count()
    }

    fn opens(&self) -> impl Iterator<Item = &Open> {
        self.open
            .values()
            .chain(self.locked_ev.iter())
            .chain(self.asleep_ev.iter())
    }

    /// The events as they would read if everything were written now: for tests and replay
    /// checks that don't need a store.
    pub fn snapshot(&self) -> Vec<(BucketRef, Event)> {
        let mut all: Vec<&Open> = self.closed.iter().chain(self.opens()).collect();
        all.sort_by_key(|o| o.seq);
        all.into_iter()
            .map(|o| (o.bucket.clone(), o.event.clone()))
            .collect()
    }

    /// Hands every new or changed event to `write` in creation order. `write` sets `row_id`
    /// on inserts. If it fails, nothing is lost: the events stay queued.
    pub fn flush_with<E>(
        &mut self,
        write: impl FnOnce(&mut [Write]) -> Result<(), E>,
    ) -> Result<usize, E> {
        let closed = std::mem::take(&mut self.closed);
        let mut writes: Vec<Write> = closed.iter().map(|o| o.write(false)).collect();
        writes.extend(
            self.opens()
                .filter(|o| o.needs_write())
                .map(|o| o.write(true)),
        );
        if writes.is_empty() {
            return Ok(0);
        }
        writes.sort_by_key(|w| w.seq);
        match write(&mut writes) {
            Ok(()) => {
                for w in writes.iter().filter(|w| w.still_open) {
                    let open = self
                        .open
                        .values_mut()
                        .chain(self.locked_ev.iter_mut())
                        .chain(self.asleep_ev.iter_mut())
                        .find(|o| o.seq == w.seq);
                    if let Some(o) = open {
                        o.row_id = w.row_id;
                        o.dirty = false;
                    }
                }
                Ok(writes.len())
            }
            Err(e) => {
                // The transaction rolled back: closed events go back in the queue unchanged,
                // open ones are still marked as needing a write.
                let mut back = closed;
                back.append(&mut self.closed);
                self.closed = back;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(kind: BucketKind) -> BucketRef {
        BucketRef::new(kind, "w", "h")
    }

    fn app(id: &str) -> EventData {
        EventData::App {
            app_id: id.into(),
            app_name: id.into(),
        }
    }

    fn events(e: &Engine, kind: BucketKind) -> Vec<(Ms, Ms, EventData)> {
        e.snapshot()
            .into_iter()
            .filter(|(b, _)| b.kind == kind)
            .map(|(_, ev)| (ev.start, ev.end, ev.data))
            .collect()
    }

    #[test]
    fn identical_heartbeats_within_pulse_merge() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        for s in 0..60 {
            e.heartbeat(&b, s * 1000, app("a"));
        }
        // Irregular spacing, still within the pulse.
        e.heartbeat(&b, 64_000, app("a"));
        e.heartbeat(&b, 69_000, app("a"));
        assert_eq!(events(&e, BucketKind::App), vec![(0, 69_000, app("a"))]);
        assert_eq!(e.stats.extended, 61);
    }

    #[test]
    fn changed_data_closes_at_the_change_and_splits() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        for s in 0..10 {
            e.heartbeat(&b, s * 1000, app("a"));
        }
        // The change is seen 3 s after the last heartbeat (within the pulse): A lasts until it.
        e.heartbeat(&b, 12_000, app("b"));
        e.heartbeat(&b, 13_000, app("b"));
        assert_eq!(
            events(&e, BucketKind::App),
            vec![(0, 12_000, app("a")), (12_000, 13_000, app("b"))]
        );
    }

    #[test]
    fn a_gap_longer_than_the_pulse_closes_without_bridging() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        e.heartbeat(&b, 0, app("a"));
        e.heartbeat(&b, 5_000, app("a")); // exactly the pulse: still merges
        e.heartbeat(&b, 10_001, app("a")); // 5.001 s later: a gap
        e.heartbeat(&b, 11_000, app("a"));
        assert_eq!(
            events(&e, BucketKind::App),
            vec![(0, 5_000, app("a")), (10_001, 11_000, app("a"))]
        );
        assert_eq!(e.stats.gaps, 1);
    }

    #[test]
    fn a_forward_clock_jump_is_a_gap_not_activity() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        let sys = bucket(BucketKind::System);
        e.heartbeat(&b, 0, app("a"));
        e.heartbeat(&b, 1_000, app("a"));
        // Unreported +1 h jump: one second of real time passes.
        e.heartbeat(&b, 3_602_000, app("a"));
        // Reported jump, then heartbeats continue.
        e.system(
            &sys,
            7_203_000,
            SystemTransition::ClockJump {
                delta_ms: 3_600_000,
            },
        );
        e.heartbeat(&b, 7_203_000, app("a"));
        e.heartbeat(&b, 7_204_000, app("a"));
        let total: Ms = events(&e, BucketKind::App)
            .iter()
            .map(|(s, e, _)| e - s)
            .sum();
        assert_eq!(total, 2_000, "a jump must never count as time");
        assert!(events(&e, BucketKind::System).contains(&(
            7_203_000,
            7_203_000,
            EventData::ClockJump {
                delta_ms: 3_600_000
            }
        )));
    }

    #[test]
    fn a_backward_clock_jump_closes_and_restarts_without_negative_time() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        for s in 0..=600 {
            e.heartbeat(&b, 100_000 + s * 1000, app("a"));
        }
        // The clock steps back 5 minutes; the same app keeps reporting.
        for s in 0..120 {
            e.heartbeat(&b, 401_000 + s * 1000, app("a"));
        }
        let ev = events(&e, BucketKind::App);
        assert_eq!(
            ev,
            vec![(100_000, 700_000, app("a")), (401_000, 520_000, app("a"))]
        );
        assert!(ev.iter().all(|(s, e, _)| e >= s));
        assert_eq!(e.stats.clock_back, 1);
        // Exactly one marker, with the size of the step.
        let markers = events(&e, BucketKind::System);
        assert_eq!(
            markers,
            vec![(
                401_000,
                401_000,
                EventData::ClockJump { delta_ms: -299_000 }
            )]
        );
    }

    #[test]
    fn late_duplicates_within_jitter_do_not_count_as_jumps() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        e.heartbeat(&b, 10_000, app("a"));
        e.heartbeat(&b, 12_000, app("a"));
        e.heartbeat(&b, 11_500, app("a")); // 0.5 s late: treated as 12 000
        e.heartbeat(&b, 11_200, app("b")); // a late change: starts at 12 000, no overlap
        assert_eq!(
            events(&e, BucketKind::App),
            vec![(10_000, 12_000, app("a")), (12_000, 12_000, app("b"))]
        );
        assert_eq!(e.stats.clock_back, 0);
    }

    #[test]
    fn sleep_closes_events_and_drops_heartbeats_until_wake() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        let sys = bucket(BucketKind::System);
        for s in 0..10 {
            e.heartbeat(&b, s * 1000, app("a"));
        }
        // Sleep 2 s after the last heartbeat: the event extends to the sleep instant.
        e.system(&sys, 11_000, SystemTransition::Sleep);
        assert_eq!(e.heartbeat(&b, 12_000, app("a")), Outcome::Dropped);
        e.system(&sys, 3_600_000, SystemTransition::Wake);
        // Same data right after wake must not bridge the sleep, even though the
        // engine has no open event left to merge with.
        e.heartbeat(&b, 3_600_000, app("a"));
        e.heartbeat(&b, 3_601_000, app("a"));
        assert_eq!(
            events(&e, BucketKind::App),
            vec![(0, 11_000, app("a")), (3_600_000, 3_601_000, app("a"))]
        );
        assert_eq!(
            events(&e, BucketKind::System),
            vec![(11_000, 3_600_000, EventData::Asleep)]
        );
    }

    #[test]
    fn a_short_sleep_inside_the_pulse_still_splits() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        let sys = bucket(BucketKind::System);
        e.heartbeat(&b, 0, app("a"));
        e.heartbeat(&b, 1_000, app("a"));
        e.system(&sys, 1_000, SystemTransition::Sleep);
        e.system(&sys, 3_000, SystemTransition::Wake);
        e.heartbeat(&b, 3_000, app("a"));
        assert_eq!(
            events(&e, BucketKind::App),
            vec![(0, 1_000, app("a")), (3_000, 3_000, app("a"))]
        );
    }

    #[test]
    fn lock_drops_heartbeats_and_records_the_interval() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::Window);
        let sys = bucket(BucketKind::System);
        e.heartbeat(&b, 0, app("a"));
        e.system(&sys, 1_000, SystemTransition::Lock);
        // The watcher keeps reporting the frontmost window while locked.
        for s in 2..100 {
            assert_eq!(e.heartbeat(&b, s * 1000, app("a")), Outcome::Dropped);
        }
        e.tick(50_000);
        e.system(&sys, 100_000, SystemTransition::Unlock);
        e.heartbeat(&b, 100_000, app("a"));
        assert_eq!(
            events(&e, BucketKind::Window),
            vec![(0, 1_000, app("a")), (100_000, 100_000, app("a"))]
        );
        assert_eq!(
            events(&e, BucketKind::System),
            vec![(1_000, 100_000, EventData::Locked)]
        );
        assert_eq!(e.stats.dropped_locked, 98);
    }

    #[test]
    fn unmatched_transitions_are_ignored() {
        let mut e = Engine::new(EngineConfig::default());
        let sys = bucket(BucketKind::System);
        e.system(&sys, 0, SystemTransition::Unlock);
        e.system(&sys, 0, SystemTransition::Wake);
        assert!(e.snapshot().is_empty());
        e.system(&sys, 10, SystemTransition::Lock);
        e.system(&sys, 20, SystemTransition::Lock);
        e.system(&sys, 30, SystemTransition::Unlock);
        assert_eq!(
            events(&e, BucketKind::System),
            vec![(10, 30, EventData::Locked)]
        );
    }

    #[test]
    fn long_events_are_cut_into_contiguous_pieces() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::App);
        for s in 0..=9_000 {
            e.heartbeat(&b, s * 1000, app("a"));
        }
        let ev = events(&e, BucketKind::App);
        assert_eq!(
            ev,
            vec![
                (0, 3_600_000, app("a")),
                (3_600_000, 7_200_000, app("a")),
                (7_200_000, 9_000_000, app("a"))
            ]
        );
        // A 10-hour sleep is cut too.
        let sys = bucket(BucketKind::System);
        e.system(&sys, 9_000_000, SystemTransition::Sleep);
        e.system(&sys, 45_000_000, SystemTransition::Wake);
        let sleep = events(&e, BucketKind::System);
        assert_eq!(sleep.len(), 10);
        assert!(sleep.iter().all(|(s, e, _)| e - s <= MAX_EVENT_MS));
        assert_eq!(sleep.iter().map(|(s, e, _)| e - s).sum::<Ms>(), 36_000_000);
    }

    fn win(title: &str, doc: Option<&str>) -> EventData {
        EventData::Window {
            app_id: "com.apple.terminal".into(),
            title: title.into(),
            doc: doc.map(Into::into),
            url: None,
            domain: None,
            edited: false,
            untitled: false,
        }
    }

    fn titles(e: &Engine) -> Vec<(Ms, Ms, String)> {
        events(e, BucketKind::Window)
            .into_iter()
            .map(|(s, end, d)| (s, end, title_of(&d).unwrap_or_default().to_string()))
            .collect()
    }

    #[test]
    fn a_title_that_keeps_changing_folds_into_one_event() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::Window);
        // A title that held, then a spinner alternating every second for an hour (a glyph the
        // normaliser doesn't know), then a title that holds again.
        for s in 0..=10 {
            e.heartbeat(&b, s * 1000, win("idle", None));
        }
        for s in 11..3_611 {
            let t = if s % 2 == 0 { "◇ work" } else { "◆ work" };
            e.heartbeat(&b, s * 1000, win(t, None));
        }
        for s in 3_611..=3_700 {
            e.heartbeat(&b, s * 1000, win("done", None));
        }
        // The first change after a title that held splits at once; the hour of churn is one
        // event (cut at the hour, as every event is); "done" starts where it first showed.
        assert_eq!(
            titles(&e),
            vec![
                (0, 11_000, "idle".into()),
                (11_000, 3_611_000, "◆ work".into()),
                (3_611_000, 3_700_000, "done".into()),
            ]
        );
        assert!(e.stats.folded > 1_700, "{}", e.stats.folded);
    }

    #[test]
    fn a_change_after_a_title_that_held_splits_at_once() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::Window);
        for s in 0..=5 {
            e.heartbeat(&b, s * 1000, win("#general | Slack", None));
        }
        e.heartbeat(&b, 6_000, win("#random | Slack", None));
        e.heartbeat(&b, 7_000, win("#random | Slack", None));
        assert_eq!(
            titles(&e),
            vec![
                (0, 6_000, "#general | Slack".into()),
                (6_000, 7_000, "#random | Slack".into())
            ]
        );
    }

    #[test]
    fn quick_changes_fold_and_the_title_that_holds_starts_when_it_appeared() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::Window);
        for s in 0..=9 {
            e.heartbeat(&b, s * 1000, win("A", None));
        }
        // A → B at 10 s (A held: a split), B → C at 12 s (B held 2 s: folded), C holds.
        e.heartbeat(&b, 10_000, win("B", None));
        e.heartbeat(&b, 11_000, win("B", None));
        for s in 12..=20 {
            e.heartbeat(&b, s * 1000, win("C", None));
        }
        assert_eq!(
            titles(&e),
            vec![
                (0, 10_000, "A".into()),
                (10_000, 12_000, "B".into()),
                (12_000, 20_000, "C".into())
            ]
        );
        // Back to the event's own title before the other settles: one event.
        let mut e = Engine::new(EngineConfig::default());
        for s in 0..=9 {
            e.heartbeat(&b, s * 1000, win("A", None));
        }
        e.heartbeat(&b, 10_000, win("B", None)); // split: A held
        e.heartbeat(&b, 11_000, win("C", None)); // folded into B
        for s in 12..=30 {
            e.heartbeat(&b, s * 1000, win("B", None));
        }
        assert_eq!(
            titles(&e),
            vec![(0, 10_000, "A".into()), (10_000, 30_000, "B".into())]
        );
    }

    #[test]
    fn a_page_takes_its_first_title_at_once() {
        // A tab navigates (a new URL, its title not loaded yet), and its title arrives 100 ms
        // later: the title is the page's, not churn, so it shows at once.
        let mut e = Engine::new(EngineConfig::default());
        let t = bucket(BucketKind::Browser);
        let tab = |url: &str, title: &str| EventData::Browser {
            url: url.into(),
            domain: Some("x.example".into()),
            title: title.into(),
        };
        for s in 0..=10 {
            e.heartbeat(&t, s * 1_000, tab("https://x.example/1", "One"));
        }
        e.heartbeat(&t, 10_000, tab("https://x.example/2", ""));
        e.heartbeat(&t, 10_100, tab("https://x.example/2", "Two"));
        e.heartbeat(&t, 11_000, tab("https://x.example/2", "Two"));
        let got: Vec<_> = events(&e, BucketKind::Browser)
            .into_iter()
            .map(|(s, end, d)| (s, end, title_of(&d).unwrap_or_default().to_string()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 10_000, "One".into()),
                (10_000, 10_100, String::new()),
                (10_100, 11_000, "Two".into())
            ]
        );
    }

    #[test]
    fn another_document_or_page_always_splits_at_once() {
        let mut e = Engine::new(EngineConfig::default());
        let b = bucket(BucketKind::Window);
        e.heartbeat(&b, 0, win("◇ a", Some("/x/a.txt")));
        e.heartbeat(&b, 1_000, win("◇ a", Some("/x/a.txt")));
        e.heartbeat(&b, 2_000, win("◆ a", Some("/x/a.txt"))); // the document's first title: at once
        e.heartbeat(&b, 3_000, win("◇ a", Some("/x/a.txt"))); // then churn: folded
        e.heartbeat(&b, 3_500, win("◇ a", Some("/x/b.txt"))); // another document: at once
        e.heartbeat(&b, 4_000, win("◇ a", Some("/x/b.txt")));
        let ev = events(&e, BucketKind::Window);
        let spans: Vec<_> = ev.iter().map(|(s, e, _)| (*s, *e)).collect();
        assert_eq!(spans, vec![(0, 2_000), (2_000, 3_500), (3_500, 4_000)]);
        // Tabs: the same URL folds its title; another URL splits.
        let mut e = Engine::new(EngineConfig::default());
        let t = bucket(BucketKind::Browser);
        let tab = |url: &str, title: &str| EventData::Browser {
            url: url.into(),
            domain: Some("x.example".into()),
            title: title.into(),
        };
        e.heartbeat(&t, 0, tab("https://x.example/1", "a"));
        e.heartbeat(&t, 1_000, tab("https://x.example/1", "b")); // the page's first title
        e.heartbeat(&t, 2_000, tab("https://x.example/1", "c")); // churn: folded
        e.heartbeat(&t, 3_000, tab("https://x.example/2", "c")); // another page: at once
        let got: Vec<_> = events(&e, BucketKind::Browser)
            .into_iter()
            .map(|(s, end, d)| (s, end, title_of(&d).unwrap_or_default().to_string()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, 1_000, "a".into()),
                (1_000, 3_000, "b".into()),
                (3_000, 3_000, "c".into())
            ]
        );
    }

    #[test]
    fn flush_writes_in_creation_order_and_retries_on_failure() {
        let mut e = Engine::new(EngineConfig::default());
        let a = bucket(BucketKind::App);
        let w = bucket(BucketKind::Window);
        e.heartbeat(&a, 0, app("a"));
        e.heartbeat(&w, 0, app("w"));
        e.heartbeat(&a, 1_000, app("b"));
        // A failed write keeps everything queued.
        let r: Result<usize, &str> = e.flush_with(|_| Err("disk full"));
        assert!(r.is_err());
        assert_eq!(e.pending(), 3);
        let mut seen = vec![];
        let n = e
            .flush_with(|ws| {
                for (i, w) in ws.iter_mut().enumerate() {
                    seen.push((w.seq, w.row_id));
                    w.row_id.get_or_insert(i as i64 + 1);
                }
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(n, 3);
        assert_eq!(seen, vec![(0, None), (1, None), (2, None)]);
        assert_eq!(e.pending(), 0);
        // Extending an open event turns into an update of its row.
        e.heartbeat(&a, 2_000, app("b"));
        let mut updates = vec![];
        e.flush_with(|ws| {
            updates.extend(ws.iter().map(|w| (w.row_id, w.event.end)));
            Ok::<_, ()>(())
        })
        .unwrap();
        assert_eq!(updates, vec![(Some(3), 2_000)]);
    }
}
