//! From stored events to the timeline: one state and attribution per instant, as maximal
//! segments. This is `docs/METRICS.md` §1; every metric folds over its output.

use crate::model::{Bucket, EventData, StoredEvent};
use crate::Ms;
use kudu_capture::BucketKind;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Asleep,
    Locked,
    Untracked,
    Idle,
    Excluded,
    Active,
}

impl State {
    /// Active time is `active` plus `excluded`: at the machine, not idle.
    pub fn is_active_time(self) -> bool {
        matches!(self, State::Active | State::Excluded)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start: Ms,
    pub end: Ms,
    pub state: State,
    /// Set only for `Active` segments.
    pub app: Option<String>,
    pub doc: Option<String>,
    pub domain: Option<String>,
    pub title: Option<String>,
}

impl Segment {
    pub fn duration(&self) -> Ms {
        self.end - self.start
    }

    fn same_as(&self, other: &Segment) -> bool {
        self.state == other.state
            && self.app == other.app
            && self.doc == other.doc
            && self.domain == other.domain
            && self.title == other.title
    }
}

/// A bucket's events after cleaning: clipped, non-overlapping, sorted by start.
struct Track<'a> {
    pieces: Vec<(Ms, Ms, &'a EventData)>,
    cursor: usize,
}

impl<'a> Track<'a> {
    /// The piece covering the elementary interval that starts at `t`, if any. Calls must come
    /// with non-decreasing `t`.
    fn at(&mut self, t: Ms) -> Option<&'a EventData> {
        while self.cursor < self.pieces.len() && self.pieces[self.cursor].1 <= t {
            self.cursor += 1;
        }
        match self.pieces.get(self.cursor) {
            Some(&(s, _, d)) if s <= t => Some(d),
            _ => None,
        }
    }
}

/// Clips to `[from, to)` and drops any part of an event that overlaps time covered by an
/// earlier-recorded event of the same bucket (only possible after a backward clock jump).
fn clean(mut events: Vec<&StoredEvent>, from: Ms, to: Ms) -> Vec<(Ms, Ms, &EventData)> {
    events.sort_by_key(|e| e.id);
    let mut covered: Vec<(Ms, Ms)> = Vec::new(); // sorted, disjoint
    let mut max_end = Ms::MIN;
    let mut out = Vec::with_capacity(events.len());
    for e in events {
        let (s, t) = (e.event.start.max(from), e.event.end.min(to));
        if s >= t {
            continue;
        }
        if s >= max_end {
            // The usual case: after everything recorded so far.
            out.push((s, t, &e.event.data));
            match covered.last_mut() {
                Some(last) if last.1 == s => last.1 = t,
                _ => covered.push((s, t)),
            }
        } else {
            // Keep only the parts not yet covered.
            let mut cursor = s;
            for &(cs, ce) in &covered {
                if ce <= cursor {
                    continue;
                }
                if cs >= t {
                    break;
                }
                if cs > cursor {
                    out.push((cursor, cs, &e.event.data));
                }
                cursor = cursor.max(ce);
                if cursor >= t {
                    break;
                }
            }
            if cursor < t {
                out.push((cursor, t, &e.event.data));
            }
            covered.push((s, t));
            covered = union(covered);
        }
        max_end = max_end.max(t);
    }
    out.sort_by_key(|p| p.0);
    out
}

/// Merges intervals into a sorted, disjoint list.
fn union(mut v: Vec<(Ms, Ms)>) -> Vec<(Ms, Ms)> {
    v.sort();
    let mut out: Vec<(Ms, Ms)> = Vec::with_capacity(v.len());
    for (s, e) in v {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

fn covers(intervals: &[(Ms, Ms)], cursor: &mut usize, t: Ms) -> bool {
    while *cursor < intervals.len() && intervals[*cursor].1 <= t {
        *cursor += 1;
    }
    intervals.get(*cursor).is_some_and(|&(s, _)| s <= t)
}

/// The first track (lowest bucket id) covering `t`. Every track is advanced.
fn first<'a>(tracks: &mut [Track<'a>], t: Ms) -> Option<&'a EventData> {
    let mut found = None;
    for tr in tracks.iter_mut() {
        let d = tr.at(t);
        if found.is_none() {
            found = d;
        }
    }
    found
}

/// Builds the timeline of one host over `[from, to)` from its buckets and their events.
pub fn build(buckets: &[Bucket], events: &[StoredEvent], from: Ms, to: Ms) -> Vec<Segment> {
    if to <= from {
        return Vec::new();
    }
    let mut by_bucket: HashMap<i64, Vec<&StoredEvent>> = HashMap::new();
    for e in events {
        by_bucket.entry(e.bucket_id).or_default().push(e);
    }
    let mut sorted: Vec<&Bucket> = buckets.iter().collect();
    sorted.sort_by_key(|b| b.id);

    let mut apps = Vec::new();
    let mut windows = Vec::new();
    let mut afks = Vec::new();
    let mut browsers: Vec<(String, Track)> = Vec::new();
    let mut locked = Vec::new();
    let mut asleep = Vec::new();
    let mut bounds = vec![from, to];
    for b in sorted {
        let evs = by_bucket.remove(&b.id).unwrap_or_default();
        if b.kind == BucketKind::System {
            for e in evs {
                let (s, t) = (e.event.start.max(from), e.event.end.min(to));
                if s >= t {
                    continue;
                }
                match e.event.data {
                    EventData::Locked => locked.push((s, t)),
                    EventData::Asleep => asleep.push((s, t)),
                    _ => {}
                }
            }
            continue;
        }
        let pieces = clean(evs, from, to);
        bounds.extend(pieces.iter().flat_map(|p| [p.0, p.1]));
        let track = Track { pieces, cursor: 0 };
        match b.kind {
            BucketKind::App => apps.push(track),
            BucketKind::Window => windows.push(track),
            BucketKind::Afk => afks.push(track),
            BucketKind::Browser => {
                if let Some(app) = &b.app {
                    browsers.push((app.clone(), track));
                }
            }
            BucketKind::System | BucketKind::Calendar => {}
        }
    }
    let locked = union(locked);
    let asleep = union(asleep);
    bounds.extend(
        locked
            .iter()
            .chain(asleep.iter())
            .flat_map(|&(s, e)| [s, e]),
    );
    bounds.sort_unstable();
    bounds.dedup();

    let (mut lc, mut ac) = (0usize, 0usize);
    let mut out: Vec<Segment> = Vec::new();
    for w in bounds.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b || a < from || b > to {
            continue;
        }
        let app_ev = first(&mut apps, a);
        let win_ev = first(&mut windows, a);
        let afk_ev = first(&mut afks, a);
        let mut browser_hits: Vec<(&str, Option<&EventData>)> = Vec::with_capacity(browsers.len());
        for (app, tr) in browsers.iter_mut() {
            browser_hits.push((app.as_str(), tr.at(a)));
        }
        let is_asleep = covers(&asleep, &mut ac, a);
        let is_locked = covers(&locked, &mut lc, a);

        let app: Option<&str> = match app_ev {
            Some(d) => d.app_id(),
            None => win_ev.and_then(EventData::app_id),
        };
        let window = match (win_ev, app) {
            (Some(d @ EventData::Window { app_id, .. }), Some(app)) if app_id == app => Some(d),
            _ => None,
        };
        let browser = app.and_then(|app| {
            browser_hits
                .iter()
                .find(|(b, d)| *b == app && d.is_some())
                .and_then(|(_, d)| *d)
        });
        let idle = matches!(afk_ev, Some(EventData::Afk { idle: true }));
        let excluded = app_ev.is_some_and(EventData::is_excluded)
            || win_ev.is_some_and(EventData::is_excluded)
            || browser.is_some_and(EventData::is_excluded);

        let state = if is_asleep {
            State::Asleep
        } else if is_locked {
            State::Locked
        } else if app_ev.is_none() && win_ev.is_none() {
            State::Untracked
        } else if idle {
            State::Idle
        } else if excluded {
            State::Excluded
        } else {
            State::Active
        };

        let mut seg = Segment {
            start: a,
            end: b,
            state,
            app: None,
            doc: None,
            domain: None,
            title: None,
        };
        if state == State::Active {
            seg.app = app.map(str::to_string);
            let (w_doc, w_domain, w_title) = match window {
                Some(EventData::Window {
                    doc, domain, title, ..
                }) => (doc.as_deref(), domain.as_deref(), Some(title.as_str())),
                _ => (None, None, None),
            };
            let (b_url, b_domain, b_title) = match browser {
                Some(EventData::Browser { url, domain, title }) => (
                    Some(url.as_str()).filter(|u| !u.is_empty()),
                    domain.as_deref(),
                    Some(title.as_str()),
                ),
                _ => (None, None, None),
            };
            seg.doc = w_doc.or(b_url).map(str::to_string);
            seg.domain = b_domain.or(w_domain).map(str::to_string);
            // A browser's window keeps no title (it fails closed); its tab's title, from the
            // extension, is what was in front.
            seg.title = w_title
                .filter(|t| !t.is_empty())
                .or(b_title)
                .map(str::to_string);
        }
        match out.last_mut() {
            Some(last) if last.end == seg.start && last.same_as(&seg) => last.end = seg.end,
            _ => out.push(seg),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Event;

    fn bucket(id: i64, kind: BucketKind, app: Option<&str>) -> Bucket {
        Bucket {
            id,
            kind,
            watcher: "w".into(),
            host: "h".into(),
            app: app.map(Into::into),
        }
    }

    fn ev(id: i64, bucket_id: i64, start: Ms, end: Ms, data: EventData) -> StoredEvent {
        StoredEvent {
            id,
            bucket_id,
            event: Event { start, end, data },
        }
    }

    fn app(id: &str) -> EventData {
        EventData::App {
            app_id: id.into(),
            app_name: id.into(),
        }
    }

    #[test]
    fn overlaps_after_a_backward_jump_keep_the_earlier_recording() {
        let buckets = [bucket(1, BucketKind::App, None)];
        let events = [ev(1, 1, 100, 200, app("a")), ev(2, 1, 150, 300, app("b"))];
        let segs = build(&buckets, &events, 0, 400);
        let active: Vec<_> = segs
            .iter()
            .filter(|s| s.state == State::Active)
            .map(|s| (s.start, s.end, s.app.clone().unwrap()))
            .collect();
        assert_eq!(
            active,
            vec![(100, 200, "a".to_string()), (200, 300, "b".to_string())]
        );
        // An even earlier start, recorded later, only fills what was not covered.
        let events = [ev(1, 1, 100, 200, app("a")), ev(2, 1, 50, 250, app("b"))];
        let segs = build(&buckets, &events, 0, 400);
        let total_b: Ms = segs
            .iter()
            .filter(|s| s.app.as_deref() == Some("b"))
            .map(Segment::duration)
            .sum();
        assert_eq!(total_b, 50 + 50);
    }

    #[test]
    fn state_precedence() {
        let buckets = [
            bucket(1, BucketKind::App, None),
            bucket(2, BucketKind::Afk, None),
            bucket(3, BucketKind::System, None),
        ];
        let events = [
            ev(1, 1, 0, 60, app("a")),
            ev(2, 2, 10, 20, EventData::Afk { idle: true }),
            ev(3, 3, 30, 40, EventData::Locked),
            ev(4, 3, 35, 50, EventData::Asleep),
            ev(5, 1, 60, 70, EventData::Excluded),
            ev(6, 1, 70, 100, app("a")),
        ];
        let segs = build(&buckets, &events, 0, 120);
        let states: Vec<_> = segs.iter().map(|s| (s.start, s.end, s.state)).collect();
        assert_eq!(
            states,
            vec![
                (0, 10, State::Active),
                (10, 20, State::Idle),
                (20, 30, State::Active),
                (30, 35, State::Locked),
                (35, 50, State::Asleep),
                (50, 60, State::Active),
                (60, 70, State::Excluded),
                (70, 100, State::Active),
                (100, 120, State::Untracked),
            ]
        );
    }

    #[test]
    fn browser_time_counts_only_while_the_browser_is_in_front() {
        let buckets = [
            bucket(1, BucketKind::App, None),
            bucket(2, BucketKind::Browser, Some("chrome")),
        ];
        let tab = EventData::Browser {
            url: "https://gh.example/x".into(),
            domain: Some("gh.example".into()),
            title: "t".into(),
        };
        let events = [
            ev(1, 1, 0, 100, app("chrome")),
            ev(2, 1, 100, 200, app("code")),
            ev(3, 2, 0, 200, tab),
            ev(4, 2, 200, 300, EventData::Excluded),
            ev(5, 1, 200, 300, app("code")),
        ];
        let segs = build(&buckets, &events, 0, 300);
        let summary: Vec<_> = segs
            .iter()
            .map(|s| (s.start, s.end, s.state, s.app.clone(), s.domain.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (
                    0,
                    100,
                    State::Active,
                    Some("chrome".into()),
                    Some("gh.example".into())
                ),
                // The tab keeps reporting, the excluded tab too, but code is in front.
                (100, 300, State::Active, Some("code".into()), None),
            ]
        );
    }

    #[test]
    fn a_browser_window_shows_its_tab_and_stays_hidden_without_one() {
        // The browser's window fails closed (an empty title, nothing else); the extension's
        // tab fills it in for the same span. METRICS.md §1.3.
        let buckets = [
            bucket(1, BucketKind::App, None),
            bucket(2, BucketKind::Window, None),
            bucket(3, BucketKind::Browser, Some("chrome")),
        ];
        let hidden = EventData::Window {
            app_id: "chrome".into(),
            title: String::new(),
            doc: None,
            url: None,
            domain: None,
            edited: false,
            untitled: false,
        };
        let tab = EventData::Browser {
            url: "https://gh.example/x".into(),
            domain: Some("gh.example".into()),
            title: "Issues".into(),
        };
        let events = [
            ev(1, 1, 0, 300, app("chrome")),
            ev(2, 2, 0, 300, hidden),
            ev(3, 3, 0, 100, tab),
            ev(4, 3, 200, 300, EventData::Excluded),
        ];
        let segs = build(&buckets, &events, 0, 300);
        let summary: Vec<_> = segs
            .iter()
            .map(|s| {
                (
                    s.start,
                    s.end,
                    s.state,
                    s.doc.clone(),
                    s.domain.clone(),
                    s.title.clone(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (
                    0,
                    100,
                    State::Active,
                    Some("https://gh.example/x".into()),
                    Some("gh.example".into()),
                    Some("Issues".into())
                ),
                // No tab reported: the page stays hidden (no doc, domain or title).
                (100, 200, State::Active, None, None, None),
                // An excluded tab: excluded time, with no detail.
                (200, 300, State::Excluded, None, None, None),
            ]
        );
    }
}
