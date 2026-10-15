//! Stretches: the units contexts and activity types are given to, and that the label tool walks
//! through. A stretch is time on one subject (a file, a site's project, a window, an app), with
//! the short interruptions inside it, within one sitting.
//!
//! From the timeline's segments (METRICS.md §1):
//! 1. A **sitting** ends at any time that isn't active time (idle, locked, asleep, untracked).
//! 2. Consecutive segments on the same **subject** form a run. The subject is the document's
//!    path; else, for a web page, its site's project (`github.com/acme/widgets`, one Google
//!    Doc, one Notion page, else the host); else the app and the window's title; else the app.
//!    Excluded time has no subject.
//! 3. Runs on one subject, with interruptions shorter than [`ABSORB_MS`] in total between them,
//!    are one stretch; the interruption's time belongs to it (a glance at Slack while writing
//!    is part of the writing).
//! 4. A stretch shorter than [`MIN_STRETCH_MS`] joins the stretch before it in the sitting (the
//!    one after, if it opens the sitting). A stretch of excluded time alone is no stretch.

use super::{url_body, Item};
use crate::segments::{Segment, State};
use crate::Ms;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Interruptions shorter than this, in total, stay inside the stretch around them.
pub const ABSORB_MS: Ms = 60_000;
/// A stretch shorter than this joins its neighbour.
pub const MIN_STRETCH_MS: Ms = 30_000;

/// What a stretch is about.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Subject {
    /// A file or folder path.
    File(String),
    /// A site's project: host and the path that names it.
    Site(String),
    /// An app's window, by title.
    Window(String, String),
    /// An app with no title or document.
    App(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stretch {
    pub start: Ms,
    pub end: Ms,
    /// Active time in it, excluded time aside: what counts towards its context.
    pub active_ms: Ms,
    pub excluded_ms: Ms,
    pub subject: Subject,
    /// The item it is classified from: the one with the most time on its subject.
    pub item: Item,
    /// Its distinct titles, most time first, at most three.
    pub titles: Vec<String>,
    /// Its active time, excluded time aside, as intervals.
    pub pieces: Vec<(Ms, Ms)>,
    /// Which sitting of the range it is in, from 0.
    pub sitting: usize,
}

/// The pages of one project, for the sites that put a project in the path: a repository, a
/// Google document, a Notion page, a SharePoint site. Anything else is its host.
pub fn site_group(url: &str) -> String {
    let body = url_body(url);
    let (host, path) = match body.find('/') {
        Some(i) => (&body[..i], &body[i..]),
        None => (body.as_str(), ""),
    };
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let n = match host {
        "github.com" | "gitlab.com" | "bitbucket.org" | "codeberg.org" => 2,
        "docs.google.com" => 3,
        h if h == "notion.so" || h.ends_with(".notion.so") || h.ends_with(".notion.site") => 1,
        h if h.ends_with(".sharepoint.com") => 2,
        _ => 0,
    };
    let n = n.min(segs.len());
    if n == 0 {
        host.to_string()
    } else {
        format!("{host}/{}", segs[..n].join("/"))
    }
}

fn subject_of(seg: &Segment) -> Option<Subject> {
    if seg.state != State::Active {
        return None;
    }
    let app = seg.app.clone().unwrap_or_default();
    if let Some(doc) = &seg.doc {
        return Some(if super::is_url(doc) {
            Subject::Site(site_group(doc))
        } else {
            Subject::File(doc.clone())
        });
    }
    match seg.title.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => Some(Subject::Window(app, t.to_string())),
        None => Some(Subject::App(app)),
    }
}

fn item_of(seg: &Segment) -> Item {
    Item {
        app: seg.app.clone().unwrap_or_default(),
        doc: seg.doc.clone(),
        domain: seg.domain.clone(),
        title: seg.title.clone().filter(|t| !t.is_empty()),
    }
}

/// One run of segments on one subject (`None`: excluded time).
struct Run<'a> {
    subject: Option<Subject>,
    segs: Vec<&'a Segment>,
}

impl Run<'_> {
    fn start(&self) -> Ms {
        self.segs[0].start
    }
    fn end(&self) -> Ms {
        self.segs[self.segs.len() - 1].end
    }
    fn duration(&self) -> Ms {
        self.segs.iter().map(|s| s.duration()).sum()
    }
}

/// A stretch being built: its runs, and the subject they are on.
struct Group<'a> {
    subject: Option<Subject>,
    runs: Vec<Run<'a>>,
}

impl Group<'_> {
    fn duration(&self) -> Ms {
        self.runs.iter().map(Run::duration).sum()
    }
}

/// The stretches of a timeline, in time order.
pub fn stretches(segs: &[Segment]) -> Vec<Stretch> {
    // 1–2: sittings of runs.
    let mut sittings: Vec<Vec<Run>> = Vec::new();
    let mut current: Vec<Run> = Vec::new();
    for seg in segs {
        if !seg.state.is_active_time() {
            if !current.is_empty() {
                sittings.push(std::mem::take(&mut current));
            }
            continue;
        }
        let subject = subject_of(seg);
        match current.last_mut() {
            Some(run) if run.subject == subject && run.end() == seg.start => run.segs.push(seg),
            _ => current.push(Run {
                subject,
                segs: vec![seg],
            }),
        }
    }
    if !current.is_empty() {
        sittings.push(current);
    }

    let mut out = Vec::new();
    for (sitting, runs) in sittings.into_iter().enumerate() {
        // 3: runs on one subject with short interruptions between them.
        let mut groups: Vec<Group> = Vec::new();
        let mut runs = runs.into_iter().peekable();
        while let Some(first) = runs.next() {
            let subject = first.subject.clone();
            let mut group = vec![first];
            if subject.is_some() {
                // Look ahead for the same subject within the interruption limit.
                let mut pending: Vec<Run> = Vec::new();
                let mut gap: Ms = 0;
                while let Some(next) = runs.peek() {
                    if next.subject == subject {
                        group.append(&mut pending);
                        group.push(runs.next().unwrap());
                        gap = 0;
                        continue;
                    }
                    gap += next.duration();
                    if gap >= ABSORB_MS {
                        break;
                    }
                    pending.push(runs.next().unwrap());
                }
                // What was looked at but not absorbed is still to come.
                if !pending.is_empty() {
                    let rest: Vec<Run> = pending.into_iter().chain(runs).collect();
                    runs = rest.into_iter().peekable();
                }
            }
            groups.push(Group {
                subject,
                runs: group,
            });
        }

        // 4: excluded time alone is no stretch; short stretches join a neighbour.
        let mut merged: Vec<Group> = Vec::new();
        let mut leading: Vec<Run> = Vec::new();
        for g in groups {
            if g.subject.is_none() {
                // Excluded time: inside the neighbouring stretch's span, never its subject.
                match merged.last_mut() {
                    Some(prev) => prev.runs.extend(g.runs),
                    None => leading.extend(g.runs),
                }
                continue;
            }
            let short = g.duration() < MIN_STRETCH_MS;
            match merged.last_mut() {
                Some(prev) if short => prev.runs.extend(g.runs),
                _ => {
                    let mut g = g;
                    if !leading.is_empty() {
                        let mut runs = std::mem::take(&mut leading);
                        runs.extend(g.runs);
                        g.runs = runs;
                    }
                    merged.push(g);
                }
            }
        }
        // A short first stretch joins the one after it.
        if merged.len() > 1 && merged[0].duration() < MIN_STRETCH_MS {
            let first = merged.remove(0);
            let mut runs = first.runs;
            runs.append(&mut merged[0].runs);
            merged[0].runs = runs;
        }
        for g in merged {
            out.push(build(g, sitting));
        }
    }
    out
}

fn build(g: Group, sitting: usize) -> Stretch {
    let subject = g.subject.expect("a stretch has a subject");
    let mut items: HashMap<Item, Ms> = HashMap::new();
    let mut titles: HashMap<String, Ms> = HashMap::new();
    let mut pieces: Vec<(Ms, Ms)> = Vec::new();
    let (mut active_ms, mut excluded_ms) = (0, 0);
    for run in &g.runs {
        for seg in &run.segs {
            let d = seg.duration();
            if seg.state == State::Excluded {
                excluded_ms += d;
                continue;
            }
            active_ms += d;
            match pieces.last_mut() {
                Some(last) if last.1 == seg.start => last.1 = seg.end,
                _ => pieces.push((seg.start, seg.end)),
            }
            if run.subject.as_ref() == Some(&subject) {
                *items.entry(item_of(seg)).or_default() += d;
            }
            if let Some(t) = seg.title.as_deref().filter(|t| !t.is_empty()) {
                *titles.entry(t.to_string()).or_default() += d;
            }
        }
    }
    // The longest item; ties to the smallest, so the choice never depends on hashing.
    let item = items
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(i, _)| i)
        .unwrap_or_default();
    let mut titles: Vec<(String, Ms)> = titles.into_iter().collect();
    titles.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Stretch {
        start: g.runs[0].start(),
        end: g.runs[g.runs.len() - 1].end(),
        active_ms,
        excluded_ms,
        subject,
        item,
        titles: titles.into_iter().take(3).map(|(t, _)| t).collect(),
        pieces,
        sitting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Ms = 1000;
    const M: Ms = 60 * S;

    fn seg(start: Ms, end: Ms, app: &str, doc: Option<&str>, title: &str) -> Segment {
        Segment {
            start,
            end,
            state: State::Active,
            app: Some(app.into()),
            doc: doc.map(Into::into),
            domain: doc
                .filter(|d| super::super::is_url(d))
                .map(|d| url_body(d).split('/').next().unwrap().to_string()),
            title: Some(title.into()),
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

    fn spans(st: &[Stretch]) -> Vec<(Ms, Ms, Ms, usize)> {
        st.iter()
            .map(|s| (s.start, s.end, s.active_ms, s.sitting))
            .collect()
    }

    #[test]
    fn short_interruptions_stay_inside_and_long_ones_split() {
        let doc = Some("/u/a/report.docx");
        let segs = [
            seg(0, 10 * M, "word", doc, "report.docx"),
            seg(10 * M, 10 * M + 40 * S, "slack", None, "#general"), // 40 s: absorbed
            seg(10 * M + 40 * S, 20 * M, "word", doc, "report.docx"),
            seg(20 * M, 25 * M, "slack", None, "#general"), // 5 min: its own stretch
            seg(25 * M, 30 * M, "word", doc, "report.docx"),
        ];
        let st = stretches(&segs);
        assert_eq!(
            spans(&st),
            vec![
                (0, 20 * M, 20 * M, 0),
                (20 * M, 25 * M, 5 * M, 0),
                (25 * M, 30 * M, 5 * M, 0)
            ]
        );
        assert_eq!(st[0].item.doc.as_deref(), doc);
        assert_eq!(st[0].titles, vec!["report.docx", "#general"]);
    }

    #[test]
    fn idle_and_locks_end_a_sitting_and_a_stretch() {
        let doc = Some("/u/a/report.docx");
        let segs = [
            seg(0, 10 * M, "word", doc, "r"),
            other(10 * M, 10 * M + 30 * S, State::Locked),
            seg(10 * M + 30 * S, 20 * M, "word", doc, "r"),
        ];
        let st = stretches(&segs);
        assert_eq!(st.len(), 2);
        assert_eq!((st[0].sitting, st[1].sitting), (0, 1));
    }

    #[test]
    fn short_stretches_join_a_neighbour_and_excluded_time_never_counts() {
        let segs = [
            seg(0, 10 * M, "word", Some("/u/a/r.docx"), "r"),
            seg(10 * M, 10 * M + 20 * S, "finder", None, "Downloads"), // 20 s: joins before
            seg(10 * M + 20 * S, 15 * M, "excel", Some("/u/a/b.xlsx"), "b"),
            other(15 * M, 17 * M, State::Excluded), // 2 min of a password manager
            seg(17 * M, 19 * M, "excel", Some("/u/a/c.xlsx"), "c"),
        ];
        let st = stretches(&segs);
        assert_eq!(
            spans(&st),
            vec![
                (0, 10 * M + 20 * S, 10 * M + 20 * S, 0),
                (10 * M + 20 * S, 17 * M, 15 * M - (10 * M + 20 * S), 0),
                (17 * M, 19 * M, 2 * M, 0),
            ]
        );
        assert_eq!(st[1].excluded_ms, 2 * M);
        let active: Ms = st.iter().map(|s| s.active_ms).sum();
        assert_eq!(
            active,
            19 * M - 2 * M,
            "excluded time in no stretch's total"
        );
        // A short stretch opening the sitting joins the one after it.
        let segs = [
            seg(0, 10 * S, "finder", None, "x"),
            seg(10 * S, 5 * M, "word", Some("/u/a/r.docx"), "r"),
        ];
        let st = stretches(&segs);
        assert_eq!(spans(&st), vec![(0, 5 * M, 5 * M, 0)]);
        assert_eq!(st[0].item.app, "word");
    }

    #[test]
    fn pages_of_one_project_are_one_subject() {
        let segs = [
            seg(
                0,
                5 * M,
                "chrome",
                Some("https://github.com/acme/w/pull/1"),
                "PR 1",
            ),
            seg(
                5 * M,
                9 * M,
                "chrome",
                Some("https://github.com/acme/w/issues/2"),
                "Issue 2",
            ),
            seg(
                9 * M,
                12 * M,
                "chrome",
                Some("https://github.com/acme/other"),
                "other",
            ),
        ];
        let st = stretches(&segs);
        assert_eq!(st.len(), 2);
        assert_eq!(st[0].subject, Subject::Site("github.com/acme/w".into()));
        assert_eq!(st[0].item.title.as_deref(), Some("PR 1"));
        assert_eq!(
            site_group("https://docs.google.com/document/d/ID/edit"),
            "docs.google.com/document/d/ID"
        );
        assert_eq!(site_group("https://www.example.com/a/b"), "example.com");
        assert_eq!(
            site_group("https://www.notion.so/Page-123"),
            "notion.so/Page-123"
        );
    }
}
