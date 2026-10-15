//! The metric queries. Definitions: `docs/METRICS.md` §2. Every number folds over the
//! segments built in [`crate::segments`].

use crate::contexts::{Activity, Classified, Context, FsRepos};
use crate::segments::{self, Segment, State};
use crate::store::Store;
use crate::time::{local, next_local_boundary, TimeZone, WorkingHours, HOUR_MS};
use crate::tools::Registry;
use crate::{Ms, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricsConfig {
    pub working_hours: WorkingHours,
    /// An interruption shorter than this does not end a focus block.
    pub focus_max_interruption_ms: Ms,
    /// Blocks with at least this much focus time are listed as focus blocks.
    pub focus_min_block_ms: Ms,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        MetricsConfig {
            working_hours: WorkingHours::default(),
            focus_max_interruption_ms: 120_000,
            focus_min_block_ms: 600_000,
        }
    }
}

/// A focus block (`docs/METRICS.md` §2): on a document, or, for a window without one, on its
/// app and title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusBlock {
    /// The document, for a document block.
    pub doc: Option<String>,
    /// The app and the window's title, for a window block.
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub start: Ms,
    pub end: Ms,
    pub focus_ms: Ms,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub from: Ms,
    pub to: Ms,
    pub active_ms: Ms,
    pub excluded_ms: Ms,
    pub idle_ms: Ms,
    pub locked_ms: Ms,
    pub asleep_ms: Ms,
    pub per_app_ms: BTreeMap<String, Ms>,
    pub per_doc_ms: BTreeMap<String, Ms>,
    pub per_domain_ms: BTreeMap<String, Ms>,
    pub switches: u64,
    /// `[weekday][hour]`, local, Monday = 0.
    pub switches_by_hour: Vec<Vec<u32>>,
    pub active_by_hour: Vec<Vec<Ms>>,
    /// Local date `YYYY-MM-DD` → active time. Only dates with active time.
    pub active_by_day: BTreeMap<String, Ms>,
    pub after_hours_ms: Ms,
    pub focus_blocks: Vec<FocusBlock>,
    pub longest_focus: Option<FocusBlock>,
    /// Active time by context name (I5): each stretch's context (docs/CONTEXTS.md).
    pub per_context_ms: BTreeMap<String, Ms>,
    pub unassigned_ms: Ms,
    /// Active time by activity type (I5).
    #[serde(default)]
    pub per_activity_ms: BTreeMap<String, Ms>,
    /// Active time with no activity type.
    #[serde(default)]
    pub untyped_ms: Ms,
    /// The first "preferred for" table: time per tool, context and activity type, most first.
    #[serde(default)]
    pub preferred_for: Vec<PreferredFor>,
}

/// Time in one tool, for one context and one kind of work (claude/KUDU_TOOL_LAYER.md).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreferredFor {
    /// The registry's tool id, else the app id.
    pub tool: String,
    pub context: Option<String>,
    pub activity: Option<Activity>,
    pub ms: Ms,
}

impl Metrics {
    pub fn switches_per_active_hour(&self) -> f64 {
        if self.active_ms == 0 {
            0.0
        } else {
            self.switches as f64 / (self.active_ms as f64 / HOUR_MS as f64)
        }
    }
}

/// Builds the timeline of `host` over `[from, to)`.
pub fn timeline(store: &Store, host: &str, from: Ms, to: Ms) -> Result<Vec<Segment>> {
    let buckets = store.buckets(Some(host))?;
    let events = store.events(host, from, to)?;
    Ok(segments::build(&buckets, &events, from, to))
}

/// Every metric for `host` over `[from, to)`.
pub fn compute(
    store: &Store,
    host: &str,
    from: Ms,
    to: Ms,
    cfg: &MetricsConfig,
    tz: &dyn TimeZone,
) -> Result<Metrics> {
    let segs = timeline(store, host, from, to)?;
    let classified = store.classify(&segs, &FsRepos::new())?;
    Ok(from_segments(
        &segs,
        from,
        to,
        cfg,
        tz,
        &classified,
        &store.contexts()?,
    ))
}

/// The app identity used for switches: the app id, or one shared value for excluded time.
fn identity(s: &Segment) -> Option<&str> {
    match s.state {
        State::Active => Some(s.app.as_deref().unwrap_or("")),
        State::Excluded => Some("\u{0}excluded"),
        _ => None,
    }
}

/// Every metric over a timeline, with its stretches classified (`Store::classify`).
pub fn from_segments(
    segs: &[Segment],
    from: Ms,
    to: Ms,
    cfg: &MetricsConfig,
    tz: &dyn TimeZone,
    classified: &[Classified],
    contexts: &[Context],
) -> Metrics {
    let mut m = Metrics {
        from,
        to,
        active_ms: 0,
        excluded_ms: 0,
        idle_ms: 0,
        locked_ms: 0,
        asleep_ms: 0,
        per_app_ms: BTreeMap::new(),
        per_doc_ms: BTreeMap::new(),
        per_domain_ms: BTreeMap::new(),
        switches: 0,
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
    contexts_and_activities(&mut m, segs, classified, contexts);
    let [work_start, work_end] = cfg.working_hours.boundaries_ms();

    for (i, s) in segs.iter().enumerate() {
        let d = s.duration();
        match s.state {
            State::Idle => m.idle_ms += d,
            State::Locked => m.locked_ms += d,
            State::Asleep => m.asleep_ms += d,
            State::Untracked => {}
            State::Excluded => m.excluded_ms += d,
            State::Active => {
                if let Some(app) = &s.app {
                    *m.per_app_ms.entry(app.clone()).or_default() += d;
                }
                if let Some(doc) = &s.doc {
                    *m.per_doc_ms.entry(doc.clone()).or_default() += d;
                }
                if let Some(domain) = &s.domain {
                    *m.per_domain_ms.entry(domain.clone()).or_default() += d;
                }
            }
        }
        if !s.state.is_active_time() {
            continue;
        }
        m.active_ms += d;

        // A switch: the previous instant is active time too, with another app identity.
        if i > 0 {
            let prev = &segs[i - 1];
            if prev.end == s.start && prev.state.is_active_time() && identity(prev) != identity(s) {
                m.switches += 1;
                let l = local(tz, s.start);
                m.switches_by_hour[l.weekday as usize][l.hour as usize] += 1;
            }
        }

        // Split at local hour boundaries for the heatmap, days and working hours.
        let mut a = s.start;
        while a < s.end {
            let b = next_local_boundary(tz, a, HOUR_MS).min(s.end);
            let l = local(tz, a);
            let piece = b - a;
            m.active_by_hour[l.weekday as usize][l.hour as usize] += piece;
            *m.active_by_day.entry(l.date.to_string()).or_default() += piece;
            let inside = if cfg.working_hours.weekdays[l.weekday as usize] {
                let (pa, pb) = (l.ms_of_day, l.ms_of_day + piece);
                (pb.min(work_end) - pa.max(work_start)).max(0)
            } else {
                0
            };
            m.after_hours_ms += piece - inside;
            a = b;
        }
    }

    let blocks = focus_blocks(segs, cfg.focus_max_interruption_ms);
    for b in &blocks {
        if m.longest_focus
            .as_ref()
            .is_none_or(|l| b.focus_ms > l.focus_ms)
        {
            m.longest_focus = Some(b.clone());
        }
    }
    m.focus_blocks = blocks
        .into_iter()
        .filter(|b| b.focus_ms >= cfg.focus_min_block_ms)
        .collect();
    m
}

/// What an active instant is focused on: its document, or else its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject<'a> {
    Doc(&'a str),
    Window { app: &'a str, title: &'a str },
}

fn subject(s: &Segment) -> Option<Subject<'_>> {
    if s.state != State::Active {
        return None;
    }
    if let Some(doc) = s.doc.as_deref() {
        return Some(Subject::Doc(doc));
    }
    match (s.app.as_deref(), s.title.as_deref()) {
        (Some(app), Some(title)) if !title.is_empty() => Some(Subject::Window { app, title }),
        _ => None,
    }
}

/// The scan of `docs/METRICS.md` §2 "Focus blocks", over segments.
pub fn focus_blocks(segs: &[Segment], max_interruption: Ms) -> Vec<FocusBlock> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let Some(subj) = subject(&segs[i]) else {
            i += 1;
            continue;
        };
        let start = segs[i].start;
        let mut end = segs[i].end;
        let mut focus = segs[i].duration();
        let mut last = i;
        loop {
            // Find the next instant in `subj`, giving up once the interruption is too long or
            // crosses a lock or sleep.
            let mut k = last + 1;
            let mut next = None;
            while k < segs.len() {
                let s = &segs[k];
                if s.start - end >= max_interruption
                    || matches!(s.state, State::Locked | State::Asleep)
                {
                    break;
                }
                if subject(s) == Some(subj) {
                    next = Some(k);
                    break;
                }
                k += 1;
            }
            match next {
                Some(k) => {
                    end = segs[k].end;
                    focus += segs[k].duration();
                    last = k;
                }
                None => break,
            }
        }
        let (doc, app, title) = match subj {
            Subject::Doc(d) => (Some(d.to_string()), None, None),
            Subject::Window { app, title } => {
                (None, Some(app.to_string()), Some(title.to_string()))
            }
        };
        blocks.push(FocusBlock {
            doc,
            app,
            title,
            start,
            end,
            focus_ms: focus,
        });
        i = last + 1;
    }
    blocks
}

/// Per-context and per-activity totals, from each stretch's active time, and the "preferred
/// for" table, from each active segment's tool and its stretch's context and activity type.
fn contexts_and_activities(
    m: &mut Metrics,
    segs: &[Segment],
    classified: &[Classified],
    contexts: &[Context],
) {
    let name = |id: Option<i64>| -> Option<String> {
        id.and_then(|id| contexts.iter().find(|c| c.id == id))
            .map(|c| c.name.clone())
    };
    for c in classified {
        let d = c.stretch.active_ms;
        match name(c.context) {
            Some(n) => *m.per_context_ms.entry(n).or_default() += d,
            None => m.unassigned_ms += d,
        }
        match c.activity {
            Some(a) => *m.per_activity_ms.entry(a.as_str().to_string()).or_default() += d,
            None => m.untyped_ms += d,
        }
    }
    let registry = Registry::builtin();
    let mut table: BTreeMap<(String, Option<String>, Option<Activity>), Ms> = BTreeMap::new();
    let mut k = 0;
    for s in segs.iter().filter(|s| s.state == State::Active) {
        while k < classified.len() && classified[k].stretch.end <= s.start {
            k += 1;
        }
        let Some(c) = classified.get(k).filter(|c| c.stretch.start <= s.start) else {
            continue;
        };
        let tool = registry
            .for_segment(s)
            .map(|t| t.id.clone())
            .or_else(|| s.app.clone())
            .unwrap_or_default();
        *table
            .entry((tool, name(c.context), c.activity))
            .or_default() += s.duration();
    }
    let mut rows: Vec<PreferredFor> = table
        .into_iter()
        .map(|((tool, context, activity), ms)| PreferredFor {
            tool,
            context,
            activity,
            ms,
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.ms));
    m.preferred_for = rows;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{FixedOffset, MINUTE_MS, SECOND_MS};

    fn active(start: Ms, end: Ms, app: &str, doc: Option<&str>) -> Segment {
        Segment {
            start,
            end,
            state: State::Active,
            app: Some(app.into()),
            doc: doc.map(Into::into),
            domain: None,
            title: None,
        }
    }

    fn other(start: Ms, end: Ms, state: State) -> Segment {
        Segment {
            start,
            end,
            state,
            app: None,
            doc: None,
            domain: None,
            title: None,
        }
    }

    const M: Ms = MINUTE_MS;

    #[test]
    fn focus_block_absorbs_short_interruptions_and_ends_on_long_ones() {
        let segs = [
            active(0, 10 * M, "word", Some("A")),
            active(10 * M, 11 * M, "slack", None), // 60 s: absorbed
            active(11 * M, 16 * M, "word", Some("A")),
            other(16 * M, 19 * M, State::Idle), // 3 min: ends the block
            active(19 * M, 21 * M, "word", Some("A")),
        ];
        let b = focus_blocks(&segs, 2 * M);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].start, b[0].end, b[0].focus_ms), (0, 16 * M, 15 * M));
        assert_eq!(
            (b[1].start, b[1].end, b[1].focus_ms),
            (19 * M, 21 * M, 2 * M)
        );
    }

    #[test]
    fn interruption_of_exactly_the_limit_ends_the_block() {
        let segs = [
            active(0, 10 * M, "word", Some("A")),
            active(10 * M, 12 * M, "slack", None),
            active(12 * M, 13 * M, "word", Some("A")),
        ];
        assert_eq!(focus_blocks(&segs, 2 * M).len(), 2);
        assert_eq!(focus_blocks(&segs, 2 * M + 1).len(), 1);
    }

    #[test]
    fn a_short_lock_still_ends_a_block() {
        let segs = [
            active(0, 10 * M, "word", Some("A")),
            other(10 * M, 10 * M + 5 * SECOND_MS, State::Locked),
            active(10 * M + 5 * SECOND_MS, 20 * M, "word", Some("A")),
        ];
        assert_eq!(focus_blocks(&segs, 2 * M).len(), 2);
    }

    #[test]
    fn other_documents_inside_an_interruption_belong_to_the_block() {
        let segs = [
            active(0, 10 * M, "word", Some("A")),
            active(10 * M, 11 * M, "word", Some("B")),
            active(11 * M, 20 * M, "word", Some("A")),
            active(20 * M, 40 * M, "word", Some("B")),
        ];
        let b = focus_blocks(&segs, 2 * M);
        assert_eq!(
            b.iter()
                .map(|b| (b.doc.as_deref().unwrap(), b.focus_ms))
                .collect::<Vec<_>>(),
            vec![("A", 19 * M), ("B", 20 * M)]
        );
    }

    fn win(start: Ms, end: Ms, app: &str, title: &str) -> Segment {
        Segment {
            title: Some(title.into()),
            ..active(start, end, app, None)
        }
    }

    type Subject<'a> = (Option<&'a str>, Option<&'a str>, Option<&'a str>, Ms);

    fn subjects(b: &[FocusBlock]) -> Vec<Subject<'_>> {
        b.iter()
            .map(|b| {
                (
                    b.doc.as_deref(),
                    b.app.as_deref(),
                    b.title.as_deref(),
                    b.focus_ms,
                )
            })
            .collect()
    }

    /// The first real day: the Claude app's window is always "Claude" and has no document,
    /// with glances at Safari (its page hidden, so its title is empty) in between.
    #[test]
    fn a_window_without_a_document_is_focus_on_its_app_and_title() {
        const S: Ms = SECOND_MS;
        let segs = [
            win(0, 23 * M, "com.anthropic.claudefordesktop", "Claude"),
            win(23 * M, 23 * M + 94 * S, "com.apple.safari", ""), // 94 s: under the limit
            win(
                23 * M + 94 * S,
                30 * M,
                "com.anthropic.claudefordesktop",
                "Claude",
            ),
            win(30 * M, 30 * M + 17 * S, "com.apple.safari", ""),
            win(
                30 * M + 17 * S,
                41 * M,
                "com.anthropic.claudefordesktop",
                "Claude",
            ),
            other(41 * M, 51 * M, State::Idle),
        ];
        let b = focus_blocks(&segs, 2 * M);
        assert_eq!(
            subjects(&b),
            vec![(
                None,
                Some("com.anthropic.claudefordesktop"),
                Some("Claude"),
                41 * M - 111 * S
            )],
            "one window block; the hidden pages are interruptions, never a subject"
        );
        assert_eq!((b[0].start, b[0].end), (0, 41 * M));
    }

    #[test]
    fn a_document_wins_over_its_window_title() {
        let mut seg = win(0, 20 * M, "com.apple.terminal", "bash — 80×24");
        seg.doc = Some("/Users/a/widgets".into());
        let b = focus_blocks(&[seg], 2 * M);
        assert_eq!(
            subjects(&b),
            vec![(Some("/Users/a/widgets"), None, None, 20 * M)]
        );
    }

    #[test]
    fn another_title_of_the_same_app_is_another_window() {
        let segs = [
            win(0, 10 * M, "slack", "#general"),
            win(10 * M, 11 * M, "slack", "#random"), // 60 s: absorbed
            win(11 * M, 15 * M, "slack", "#general"),
            win(15 * M, 18 * M, "slack", "#random"), // 3 min: #general's block ends
            win(18 * M, 19 * M, "slack", "#general"),
        ];
        let b = focus_blocks(&segs, 2 * M);
        assert_eq!(
            subjects(&b),
            vec![
                (None, Some("slack"), Some("#general"), 14 * M),
                (None, Some("slack"), Some("#random"), 3 * M),
                (None, Some("slack"), Some("#general"), M),
            ]
        );
    }

    #[test]
    fn no_title_or_no_window_is_no_subject() {
        let segs = [
            win(0, 30 * M, "com.apple.safari", ""),
            active(30 * M, 60 * M, "com.apple.textedit", None), // no Accessibility: no window
            other(60 * M, 90 * M, State::Excluded),
        ];
        assert!(focus_blocks(&segs, 2 * M).is_empty());
    }

    #[test]
    fn switches_need_contiguous_active_time() {
        let segs = [
            active(0, M, "a", None),
            active(M, 2 * M, "b", None),            // switch
            active(2 * M, 3 * M, "b", Some("doc")), // same app: no switch
            other(3 * M, 4 * M, State::Idle),
            active(4 * M, 5 * M, "c", None), // after idle: no switch
            other(5 * M, 6 * M, State::Excluded), // switch
            other(6 * M, 7 * M, State::Excluded), // excluded to excluded: none
            active(7 * M, 8 * M, "c", None), // switch
        ];
        let m = from_segments(
            &segs,
            0,
            8 * M,
            &MetricsConfig::default(),
            &FixedOffset::UTC,
            &[],
            &[],
        );
        assert_eq!(m.switches, 3);
        assert_eq!(m.active_ms, 7 * M);
        assert_eq!(m.excluded_ms, 2 * M);
        assert_eq!(
            m.per_app_ms.values().sum::<Ms>(),
            m.active_ms - m.excluded_ms
        );
    }

    #[test]
    fn after_hours_with_half_hour_working_edges_and_offsets() {
        // Working 08:30–17:00 Mon–Fri at -05:00. 2026-10-05 is a Monday.
        let tz = FixedOffset::minutes(-300);
        let cfg = MetricsConfig {
            working_hours: WorkingHours {
                weekdays: [true, true, true, true, true, false, false],
                start_min: 510,
                end_min: 1020,
            },
            ..Default::default()
        };
        let monday = crate::time::local_midnight(&tz, crate::time::Date::new(2026, 10, 5).unwrap());
        // 08:00–09:00 local: 30 min after hours. 16:45–17:15: 15 min. Saturday 10:00–10:20: 20 min.
        let segs = [
            active(monday + 8 * 60 * M, monday + 9 * 60 * M, "a", None),
            active(
                monday + 16 * 60 * M + 45 * M,
                monday + 17 * 60 * M + 15 * M,
                "a",
                None,
            ),
            active(
                monday + 5 * 24 * 60 * M + 10 * 60 * M,
                monday + 5 * 24 * 60 * M + 10 * 60 * M + 20 * M,
                "a",
                None,
            ),
        ];
        let m = from_segments(&segs, monday, monday + 7 * 24 * 60 * M, &cfg, &tz, &[], &[]);
        assert_eq!(m.after_hours_ms, 65 * M);
        assert_eq!(m.active_by_hour[0][8], 60 * M);
        assert_eq!(m.active_by_hour[0][16], 15 * M);
        assert_eq!(m.active_by_hour[0][17], 15 * M);
        assert_eq!(m.active_by_hour[5][10], 20 * M);
        assert_eq!(m.active_by_day.get("2026-10-05"), Some(&(90 * M)));
        assert_eq!(m.active_by_day.get("2026-10-10"), Some(&(20 * M)));
    }

    #[test]
    fn contexts_prefer_doc_prefix_then_domain_then_app() {
        use crate::contexts::{self, ClassifyInput, NoRepos, Rule, RuleKind, RuleSource};
        let contexts: Vec<Context> = ["job", "side", "course", "thesis"]
            .iter()
            .enumerate()
            .map(|(i, n)| Context {
                id: i as i64 + 1,
                name: n.to_string(),
                mode: None,
                anchor: None,
            })
            .collect();
        let rule = |id: i64, kind: RuleKind, pattern: &str, context: i64| Rule {
            id,
            kind,
            pattern: pattern.into(),
            context: Some(context),
            activity: None,
            source: RuleSource::User,
        };
        let rules = [
            rule(1, RuleKind::App, "com.tinyspeck.slackmacgap", 1),
            rule(2, RuleKind::Domain, "github.com", 2),
            rule(3, RuleKind::DocPrefix, "/Uni/", 3),
            rule(4, RuleKind::DocPrefix, "/Uni/thesis/", 4),
        ];
        let mut gh = active(0, M, "chrome", Some("https://gist.github.com/a"));
        gh.domain = Some("gist.github.com".into());
        let mut not_gh = active(M, 2 * M, "chrome", Some("https://notgithub.com/a"));
        not_gh.domain = Some("notgithub.com".into());
        // The PDFs come after a break, in a sitting of their own.
        let segs = [
            gh,
            not_gh,
            active(2 * M, 3 * M, "com.tinyspeck.slackmacgap", None),
            other(3 * M, 4 * M, State::Idle),
            active(4 * M, 5 * M, "preview", Some("/Uni/thesis/ch1.pdf")),
            active(5 * M, 6 * M, "preview", Some("/Uni/notes.pdf")),
        ];
        let classify = |rules: &[Rule]| {
            contexts::classify(
                contexts::stretches(&segs),
                &ClassifyInput {
                    rules,
                    answers: &Default::default(),
                    repos: &NoRepos,
                    registry: Registry::builtin(),
                    have_contexts: true,
                },
            )
        };
        let m = from_segments(
            &segs,
            0,
            6 * M,
            &MetricsConfig::default(),
            &FixedOffset::UTC,
            &classify(&rules),
            &contexts,
        );
        assert_eq!(m.per_context_ms.get("side"), Some(&M));
        assert_eq!(m.per_context_ms.get("job"), Some(&M));
        assert_eq!(m.per_context_ms.get("thesis"), Some(&M));
        assert_eq!(m.per_context_ms.get("course"), Some(&M));
        assert_eq!(m.unassigned_ms, M);
        // Activity types: the gist is coding, Slack communication; the page between them and
        // the PDFs have none (the page's neighbours disagree; the PDFs have none placed).
        assert_eq!(m.per_activity_ms.get("coding"), Some(&M));
        assert_eq!(m.per_activity_ms.get("communication"), Some(&M));
        assert_eq!(m.untyped_ms, 3 * M);
        // "Preferred for": GitHub's page counts under GitHub, for the side project's coding.
        assert!(m.preferred_for.contains(&PreferredFor {
            tool: "github".into(),
            context: Some("side".into()),
            activity: Some(Activity::Coding),
            ms: M,
        }));
        assert_eq!(m.preferred_for.iter().map(|p| p.ms).sum::<Ms>(), 5 * M);
        let none = from_segments(
            &segs,
            0,
            6 * M,
            &MetricsConfig::default(),
            &FixedOffset::UTC,
            &classify(&[]),
            &contexts,
        );
        assert!(none.per_context_ms.is_empty());
        assert_eq!(none.unassigned_ms, 5 * M);
    }
}
