//! The answer key: METRICS.md, implemented independently by rasterising wall time into one
//! cell per wall second (run-length encoded so memory stays flat), then scanning the cells.
//!
//! This module never calls into `kudu_capture` or any redaction/normalisation code: every
//! app id, doc and domain it uses comes straight from the hand-written `Expect` values in the
//! persona content tables.

use std::collections::BTreeMap;

use crate::civil::{civil_from_days, format_date, weekday_from_days};
use crate::content::Expect;
use crate::timeline::{SegKind, Timeline};
use crate::{AnswerKey, FocusBlockKey, Settings};

#[derive(Clone, PartialEq, Debug)]
enum AppCell {
    Excluded,
    Id(&'static str),
}

#[derive(Clone, PartialEq, Debug)]
enum WinCell {
    Excluded,
    Normal {
        app_id: &'static str,
        doc: Option<String>,
        domain: Option<String>,
        title: String,
    },
}

#[derive(Clone, PartialEq, Debug)]
enum BrCell {
    Excluded,
    Normal {
        doc: Option<String>,
        domain: Option<String>,
        title: String,
    },
}

/// A half-open wall-time range `[start, end)` carrying `data`, used for every per-bucket raw
/// and cleaned interval list below.
type Interval<T> = (i64, i64, T);

fn merge_union(mut ranges: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    ranges.sort_by_key(|r| r.0);
    let mut out: Vec<(i64, i64)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if e <= s {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        out.push((s, e));
    }
    out
}

fn covers(ranges: &[(i64, i64)], p: i64) -> bool {
    let idx = ranges.partition_point(|&(s, _)| s <= p);
    idx > 0 && ranges[idx - 1].1 > p
}

/// EVENTS.md 1.1: within one bucket, drop any part of a later-recorded event that overlaps
/// time an earlier-recorded event of the same bucket already covers ("first writer wins").
/// `raw` must be in the order the events were recorded (real-time order).
fn clean_first_writer_wins<T: Clone>(raw: Vec<Interval<T>>) -> Vec<Interval<T>> {
    let mut covered: Vec<(i64, i64)> = Vec::new();
    let mut out: Vec<Interval<T>> = Vec::new();
    for (s, e, data) in raw {
        if e <= s {
            continue;
        }
        for (fs, fe) in free_subranges(s, e, &covered) {
            out.push((fs, fe, data.clone()));
        }
        covered = merge_union({
            covered.push((s, e));
            covered
        });
    }
    out.sort_by_key(|(s, _, _)| *s);
    out
}

/// The portions of `[s, e)` not covered by any range in the sorted, merged, non-overlapping
/// `covered` list.
fn free_subranges(s: i64, e: i64, covered: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut cur = s;
    let start_idx = covered.partition_point(|&(_, ce)| ce <= s);
    for &(cs, ce) in &covered[start_idx..] {
        if cs >= e {
            break;
        }
        if cs > cur {
            out.push((cur, cs.min(e)));
        }
        cur = cur.max(ce);
        if cur >= e {
            break;
        }
    }
    if cur < e {
        out.push((cur, e));
    }
    out
}

fn find<T>(claims: &[Interval<T>], p: i64) -> Option<&T> {
    let idx = claims.partition_point(|(s, _, _)| *s <= p);
    if idx == 0 {
        return None;
    }
    let (s, e, data) = &claims[idx - 1];
    if *s <= p && p < *e {
        Some(data)
    } else {
        None
    }
}

#[derive(Clone, PartialEq, Debug)]
enum State {
    Asleep,
    Locked,
    Untracked,
    Idle,
    Excluded,
    Active {
        app: &'static str,
        doc: Option<String>,
        domain: Option<String>,
        /// METRICS.md §1.3's title: the window's if used and not empty, else the joined
        /// browser event's.
        title: Option<String>,
    },
}

struct Slice {
    start: i64,
    end: i64,
    state: State,
}

/// The truth of every active span (`Week::truth`): Use steps only (idle and locked time is no
/// one's), excluded content left out, first writer wins where a backward clock jump recorded
/// the same wall time twice.
pub(crate) fn truth_spans(tl: &Timeline, from_ms: i64) -> Vec<crate::TruthSpan> {
    let mut raw: Vec<Interval<Option<crate::content::Truth>>> = Vec::new();
    for seg in &tl.segs {
        if seg.kind != SegKind::Use {
            continue;
        }
        let content = &tl.contents[seg.content.unwrap()];
        let excluded = content.window.app.is_excluded_app
            || matches!(content.window.expect, Expect::Excluded)
            || content
                .browser
                .as_ref()
                .is_some_and(|b| matches!(b.expect, Expect::Excluded));
        let wall_s = from_ms + seg.real_start + seg.offset;
        let truth = if excluded {
            None
        } else {
            Some(content.window.truth.unwrap_or_else(|| {
                panic!(
                    "content {:?} has no truth: every persona content says what it is",
                    content.window.raw_title
                )
            }))
        };
        raw.push((wall_s, wall_s + seg.dur, truth));
    }
    let mut out: Vec<crate::TruthSpan> = Vec::new();
    for (s, e, truth) in clean_first_writer_wins(raw) {
        let Some(t) = truth else { continue };
        let context = t.context.map(str::to_string);
        match out.last_mut() {
            Some(last)
                if last.end_ms == s && last.context == context && last.activity == t.activity =>
            {
                last.end_ms = e
            }
            _ => out.push(crate::TruthSpan {
                start_ms: s,
                end_ms: e,
                context,
                activity: t.activity.to_string(),
            }),
        }
    }
    out
}

pub(crate) fn compute_key(
    tl: &Timeline,
    settings: &Settings,
    persona_slug: &str,
    seed: u64,
    host: &str,
    from_ms: i64,
    to_ms: i64,
) -> AnswerKey {
    // --- 1. Raw per-bucket intervals, in recording (real-time) order. ---
    let mut app_raw: Vec<Interval<AppCell>> = Vec::new();
    let mut win_raw: Vec<Interval<WinCell>> = Vec::new();
    let mut afk_raw: Vec<Interval<bool>> = Vec::new();
    let mut locked_raw: Vec<(i64, i64)> = Vec::new();
    let mut asleep_raw: Vec<(i64, i64)> = Vec::new();

    for seg in &tl.segs {
        let wall_s = from_ms + seg.real_start + seg.offset;
        let wall_e = wall_s + seg.dur;
        match seg.kind {
            SegKind::Use | SegKind::Idle | SegKind::Lock => {
                let content = &tl.contents[seg.content.unwrap()];
                let app_cell = if content.window.app.is_excluded_app {
                    AppCell::Excluded
                } else {
                    AppCell::Id(content.window.app.expected_id)
                };
                app_raw.push((wall_s, wall_e, app_cell));
                let win_cell = match &content.window.expect {
                    Expect::Excluded => WinCell::Excluded,
                    Expect::Normal { doc, domain } => WinCell::Normal {
                        app_id: content.window.app.expected_id,
                        doc: doc.clone(),
                        domain: domain.clone(),
                        title: content.window.expected_title(),
                    },
                };
                win_raw.push((wall_s, wall_e, win_cell));
                let idle = matches!(seg.kind, SegKind::Idle | SegKind::Lock);
                afk_raw.push((wall_s, wall_e, idle));
                if seg.kind == SegKind::Lock {
                    locked_raw.push((wall_s, wall_e));
                }
            }
            SegKind::Away => {}
            SegKind::Sleep => asleep_raw.push((wall_s, wall_e)),
        }
    }

    let mut br_raw: Vec<Interval<BrCell>> = Vec::new();
    let mut browser_app_id: Option<&'static str> = None;
    for piece in &tl.pieces {
        let bc = tl.contents[piece.content].browser.as_ref().unwrap();
        browser_app_id = Some(bc.browser.expected_id);
        let wall_s = from_ms + piece.real_start + piece.offset;
        let wall_e = from_ms + piece.real_end + piece.offset;
        let cell = match &bc.expect {
            Expect::Excluded => BrCell::Excluded,
            Expect::Normal { doc, domain } => BrCell::Normal {
                doc: doc.clone(),
                domain: domain.clone(),
                title: bc.expected_title(),
            },
        };
        br_raw.push((wall_s, wall_e, cell));
    }

    // --- 2. Clean each heartbeat bucket independently (first writer wins); union the system
    // bucket's locked/asleep events. ---
    let app_claims = clean_first_writer_wins(app_raw);
    let win_claims = clean_first_writer_wins(win_raw);
    let afk_claims = clean_first_writer_wins(afk_raw);
    let br_claims = clean_first_writer_wins(br_raw);
    let locked = merge_union(locked_raw);
    let asleep = merge_union(asleep_raw);

    // --- 3. One cell per wall second: classify every second of the week on its own. This is
    // deliberately a different method from the core's (which sweeps event boundaries); every
    // fixture boundary falls on a whole second, so the two must agree exactly. ---
    const CELL_MS: i64 = 1000;
    assert_eq!(
        from_ms % CELL_MS,
        0,
        "fixture weeks start on a whole second"
    );
    let mut slices: Vec<Slice> = Vec::with_capacity(((to_ms - from_ms) / CELL_MS) as usize / 8);
    let mut p = from_ms;
    while p < to_ms {
        let state = classify(
            p,
            &app_claims,
            &win_claims,
            &afk_claims,
            &br_claims,
            browser_app_id,
            &locked,
            &asleep,
        );
        match slices.last_mut() {
            // Run-length encode identical neighbouring cells to keep memory flat.
            Some(last) if last.end == p && last.state == state => last.end = p + CELL_MS,
            _ => slices.push(Slice {
                start: p,
                end: p + CELL_MS,
                state,
            }),
        }
        p += CELL_MS;
    }

    build_answer_key(&slices, settings, persona_slug, seed, host, from_ms, to_ms)
}

#[allow(clippy::too_many_arguments)]
fn classify(
    p: i64,
    app_claims: &[Interval<AppCell>],
    win_claims: &[Interval<WinCell>],
    afk_claims: &[Interval<bool>],
    br_claims: &[Interval<BrCell>],
    browser_app_id: Option<&'static str>,
    locked: &[(i64, i64)],
    asleep: &[(i64, i64)],
) -> State {
    if covers(asleep, p) {
        return State::Asleep;
    }
    if covers(locked, p) {
        return State::Locked;
    }
    let app_val = find(app_claims, p);
    let win_val = find(win_claims, p);
    if app_val.is_none() && win_val.is_none() {
        return State::Untracked;
    }
    if find(afk_claims, p) == Some(&true) {
        return State::Idle;
    }

    let app_excluded = matches!(app_val, Some(AppCell::Excluded));
    let win_excluded = matches!(win_val, Some(WinCell::Excluded));

    // The instant's app id (EVENTS 1.3), needed to join a browser bucket; undefined when the
    // covering event is itself excluded (it carries no app id).
    let cell_app_id: Option<&'static str> = match app_val {
        Some(AppCell::Id(id)) => Some(id),
        Some(AppCell::Excluded) => None,
        None => match win_val {
            Some(WinCell::Normal { app_id, .. }) => Some(*app_id),
            _ => None,
        },
    };

    let joined_browser: Option<&BrCell> = match (cell_app_id, browser_app_id) {
        (Some(id), Some(bid)) if id == bid => find(br_claims, p),
        _ => None,
    };
    let browser_excluded = matches!(joined_browser, Some(BrCell::Excluded));

    if app_excluded || win_excluded || browser_excluded {
        return State::Excluded;
    }

    let app_id = cell_app_id.expect("active instant must have an app id");
    let window_used = matches!(win_val, Some(WinCell::Normal { app_id: wa, .. }) if *wa == app_id);
    let window_doc_domain = match win_val {
        Some(WinCell::Normal { doc, domain, .. }) if window_used => (doc.clone(), domain.clone()),
        _ => (None, None),
    };
    let browser_doc_domain = match joined_browser {
        Some(BrCell::Normal { doc, domain, .. }) => (doc.clone(), domain.clone()),
        _ => (None, None),
    };
    let title = match (win_val, joined_browser) {
        (Some(WinCell::Normal { title, .. }), _) if window_used && !title.is_empty() => {
            Some(title.clone())
        }
        (_, Some(BrCell::Normal { title, .. })) => Some(title.clone()),
        _ => None,
    };

    let doc = if window_used && window_doc_domain.0.is_some() {
        window_doc_domain.0.clone()
    } else {
        browser_doc_domain.0.clone()
    };
    let domain = if browser_doc_domain.1.is_some() {
        browser_doc_domain.1
    } else {
        window_doc_domain.1
    };

    State::Active {
        app: app_id,
        doc,
        domain,
        title,
    }
}

/// Local weekday (Monday = 0) and hour of a wall-clock instant.
fn local_weekday_hour(wall_ms: i64, tz_offset_min: i32) -> (u32, u32) {
    let local_ms = wall_ms + tz_offset_min as i64 * 60_000;
    let day = local_ms.div_euclid(86_400_000);
    let ms_in_day = local_ms - day * 86_400_000;
    (weekday_from_days(day), (ms_in_day / 3_600_000) as u32)
}

#[allow(clippy::too_many_arguments)]
fn build_answer_key(
    slices: &[Slice],
    settings: &Settings,
    persona_slug: &str,
    seed: u64,
    host: &str,
    from_ms: i64,
    to_ms: i64,
) -> AnswerKey {
    let mut active_ms = 0i64;
    let mut excluded_ms = 0i64;
    let mut idle_ms = 0i64;
    let mut locked_ms = 0i64;
    let mut asleep_ms = 0i64;
    let mut per_app_ms: BTreeMap<String, i64> = BTreeMap::new();
    let mut per_doc_ms: BTreeMap<String, i64> = BTreeMap::new();
    let mut per_domain_ms: BTreeMap<String, i64> = BTreeMap::new();
    let mut active_by_hour = vec![vec![0i64; 24]; 7];
    let mut active_by_day: BTreeMap<String, i64> = BTreeMap::new();
    let mut after_hours_ms = 0i64;
    let mut switches_by_hour = vec![vec![0u32; 24]; 7];

    // Per-second-equivalent accumulation, done per slice (slices are internally constant, and
    // local hour/day never changes faster than once a wall-clock hour, which is always a whole
    // number of our (second-granular) slice boundaries once split at hour edges below).
    for s in slices {
        let dur = s.end - s.start;
        match &s.state {
            State::Asleep => asleep_ms += dur,
            State::Locked => locked_ms += dur,
            State::Untracked => {}
            State::Idle => idle_ms += dur,
            State::Excluded => {
                active_ms += dur;
                excluded_ms += dur;
                accumulate_by_hour_and_day(
                    &mut active_by_hour,
                    &mut active_by_day,
                    s.start,
                    s.end,
                    settings.tz_offset_min,
                );
                after_hours_ms += after_hours_overlap(s.start, s.end, settings);
            }
            State::Active {
                app, doc, domain, ..
            } => {
                active_ms += dur;
                *per_app_ms.entry(app.to_string()).or_insert(0) += dur;
                if let Some(d) = doc {
                    *per_doc_ms.entry(d.clone()).or_insert(0) += dur;
                }
                if let Some(d) = domain {
                    *per_domain_ms.entry(d.clone()).or_insert(0) += dur;
                }
                accumulate_by_hour_and_day(
                    &mut active_by_hour,
                    &mut active_by_day,
                    s.start,
                    s.end,
                    settings.tz_offset_min,
                );
                after_hours_ms += after_hours_overlap(s.start, s.end, settings);
            }
        }
    }

    // Switches: identity is the app id for Active, "excluded" for Excluded; only counted
    // between two consecutive active-or-excluded slices.
    fn identity(s: &State) -> Option<String> {
        match s {
            State::Active { app, .. } => Some(app.to_string()),
            State::Excluded => Some("excluded".to_string()),
            _ => None,
        }
    }
    let mut switches = 0u64;
    for pair in slices.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if let (Some(ia), Some(ib)) = (identity(&a.state), identity(&b.state)) {
            if ia != ib {
                switches += 1;
                let (weekday, hour) = local_weekday_hour(b.start, settings.tz_offset_min);
                switches_by_hour[weekday as usize][hour as usize] += 1;
            }
        }
    }

    // Focus blocks: METRICS.md's literal scan.
    let (focus_blocks, longest_focus) = scan_focus_blocks(slices, settings);

    AnswerKey {
        persona: persona_slug.to_string(),
        seed,
        host: host.to_string(),
        from_ms,
        to_ms,
        tz_offset_min: settings.tz_offset_min,
        active_ms,
        excluded_ms,
        idle_ms,
        locked_ms,
        asleep_ms,
        per_app_ms,
        per_doc_ms,
        per_domain_ms,
        switches,
        switches_by_hour,
        active_by_hour,
        active_by_day,
        after_hours_ms,
        focus_blocks,
        longest_focus,
    }
}

/// Split `[start, end)` at local-hour and local-day boundaries and add each piece's duration to
/// the matching cell.
fn accumulate_by_hour_and_day(
    active_by_hour: &mut [Vec<i64>],
    active_by_day: &mut BTreeMap<String, i64>,
    start: i64,
    end: i64,
    tz_offset_min: i32,
) {
    let mut t = start;
    while t < end {
        let local_ms = t + tz_offset_min as i64 * 60_000;
        let day = local_ms.div_euclid(86_400_000);
        let ms_in_day = local_ms - day * 86_400_000;
        let hour = ms_in_day / 3_600_000;
        // wall ms of the next local-hour boundary
        let next_hour_local = (hour + 1) * 3_600_000;
        let next_boundary_wall =
            (day * 86_400_000 + next_hour_local) - tz_offset_min as i64 * 60_000;
        let piece_end = end.min(next_boundary_wall);
        let dur = piece_end - t;
        let weekday = weekday_from_days(day) as usize;
        active_by_hour[weekday][hour as usize] += dur;
        let (y, m, d) = civil_from_days(day);
        *active_by_day.entry(format_date(y, m, d)).or_insert(0) += dur;
        t = piece_end;
    }
}

fn after_hours_overlap(start: i64, end: i64, settings: &Settings) -> i64 {
    let mut total = 0i64;
    let mut t = start;
    while t < end {
        let local_ms = t + settings.tz_offset_min as i64 * 60_000;
        let day = local_ms.div_euclid(86_400_000);
        let next_day_boundary_wall =
            (day + 1) * 86_400_000 - settings.tz_offset_min as i64 * 60_000;
        let piece_end = end.min(next_day_boundary_wall);
        let weekday = weekday_from_days(day) as usize;
        if settings.working_hours.weekdays[weekday] {
            let start_wall = day * 86_400_000 + settings.working_hours.start_min as i64 * 60_000
                - settings.tz_offset_min as i64 * 60_000;
            let end_wall = day * 86_400_000 + settings.working_hours.end_min as i64 * 60_000
                - settings.tz_offset_min as i64 * 60_000;
            let seg_s = t;
            let seg_e = piece_end;
            let work_s = start_wall.max(seg_s);
            let work_e = end_wall.min(seg_e);
            let working_overlap = if work_e > work_s { work_e - work_s } else { 0 };
            total += (seg_e - seg_s) - working_overlap;
        } else {
            total += piece_end - t;
        }
        t = piece_end;
    }
    total
}

/// What an active cell is focused on (METRICS.md §2): its document, or else its window's app
/// and title when the title isn't empty.
#[derive(Clone, PartialEq, Debug)]
enum Subject<'a> {
    Doc(&'a str),
    Window(&'static str, &'a str),
}

fn scan_focus_blocks(
    slices: &[Slice],
    settings: &Settings,
) -> (Vec<FocusBlockKey>, Option<FocusBlockKey>) {
    // Flatten to the sequence of (start, end, Option<subject>, is_lock_or_sleep) the scan needs.
    struct Item<'a> {
        start: i64,
        end: i64,
        subject: Option<Subject<'a>>,
        blocks_interruption: bool, // locked or asleep
    }
    let items: Vec<Item> = slices
        .iter()
        .map(|s| {
            let subject = match &s.state {
                State::Active { doc: Some(d), .. } => Some(Subject::Doc(d.as_str())),
                State::Active {
                    app,
                    doc: None,
                    title: Some(t),
                    ..
                } if !t.is_empty() => Some(Subject::Window(app, t.as_str())),
                _ => None,
            };
            Item {
                start: s.start,
                end: s.end,
                subject,
                blocks_interruption: matches!(s.state, State::Locked | State::Asleep),
            }
        })
        .collect();

    let mut blocks: Vec<FocusBlockKey> = Vec::new();
    let mut i = 0usize;
    while i < items.len() {
        let Some(subj) = items[i].subject.clone() else {
            i += 1;
            continue;
        };
        let in_subj = |k: usize| items[k].subject.as_ref() == Some(&subj);
        let s = items[i].start;
        let mut j = i; // one past the run in `subj` starting at i
        let mut focus_ms: i64 = 0;
        while j < items.len() && in_subj(j) {
            focus_ms += items[j].end - items[j].start;
            j += 1;
        }
        let mut e = items[j - 1].end;
        loop {
            // The interruption is items[j..] up to the next instant in S.
            let mut k = j;
            let mut blocked = false;
            while k < items.len() && !in_subj(k) {
                if items[k].blocks_interruption {
                    blocked = true;
                }
                k += 1;
            }
            if k >= items.len() {
                break; // no next instant in S
            }
            let n = items[k].start;
            if n - e >= settings.focus_max_interruption_ms || blocked {
                break;
            }
            // Continue: extend through the run in S starting at k.
            let mut m = k;
            while m < items.len() && in_subj(m) {
                focus_ms += items[m].end - items[m].start;
                m += 1;
            }
            e = items[m - 1].end;
            j = m;
        }
        let (doc, app, title) = match subj {
            Subject::Doc(d) => (Some(d.to_string()), None, None),
            Subject::Window(a, t) => (None, Some(a.to_string()), Some(t.to_string())),
        };
        blocks.push(FocusBlockKey {
            doc,
            app,
            title,
            start_ms: s,
            end_ms: e,
            focus_ms,
        });
        i = j;
    }

    let focus_blocks: Vec<FocusBlockKey> = blocks
        .iter()
        .filter(|b| b.focus_ms >= settings.focus_min_block_ms)
        .cloned()
        .collect();
    let longest_focus = blocks
        .into_iter()
        .fold(None::<FocusBlockKey>, |best, b| match best {
            None => Some(b),
            Some(cur) if b.focus_ms > cur.focus_ms => Some(b),
            Some(cur) => Some(cur),
        });

    (focus_blocks, longest_focus)
}
