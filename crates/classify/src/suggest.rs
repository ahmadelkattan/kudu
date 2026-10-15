//! The context suggester: proposes contexts from clusters of signals (folders, repositories,
//! pages, sites) and the time spent on each. Proposed, never imposed: nothing is labelled until
//! the person confirms one (`contexts confirm`), and a rejected proposal isn't made again.
//!
//! 1. Every stretch has an **anchor**, from its main item: the repository its file is in (by
//!    remote), else the file's project folder, else the file; a web page's project (a
//!    repository's pages count as that repository, a Google Doc, a Notion page), else its site;
//!    else its app.
//! 2. **Seeds** are anchors that name a piece of work (not an app, not a site everyone uses for
//!    everything: a tool in the registry, a search engine) with at least [`SEED_MIN_MS`].
//! 3. Seeds that follow each other within sittings join one cluster when the time they share
//!    at their changeovers is at least [`MERGE_FRAC`] of the smaller one's time. Two
//!    repositories or two project folders never join: they are two projects.
//! 4. Anything else (apps, small anchors) is **attached** as evidence to the cluster it sits
//!    next to at least [`ATTACH_FRAC`] of the time. AI chats and browsers never are: they serve
//!    every context, and the neighbour rule places them.
//! 5. A word in the titles of two or more of a cluster's anchors, and in none outside it,
//!    names it and becomes a title-keyword rule ("Acme").
//! 6. Clusters under [`SUGGESTION_MIN_MS`], rejected, already confirmed or already placed by
//!    rules are left out; the rest are ranked by time.

use kudu_core::contexts::repo::under;
use kudu_core::contexts::stretch::site_group;
use kudu_core::contexts::{Classified, Item, Mode, RepoResolver, RuleKind, Source};
use kudu_core::time::{local, TimeZone};
use kudu_core::tools::{Category, Registry};
use kudu_core::Ms;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const SEED_MIN_MS: Ms = 15 * 60_000;
pub const MERGE_FRAC: f64 = 0.5;
pub const ATTACH_FRAC: f64 = 0.75;
/// The least time an attached anchor needs.
pub const ATTACH_MIN_MS: Ms = 2 * 60_000;
pub const SUGGESTION_MIN_MS: Ms = 30 * 60_000;
/// A cluster this much placed by rules already is covered.
pub const COVERED_FRAC: f64 = 0.8;

/// What a stretch is anchored to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Anchor {
    /// A git repository, by remote id.
    Repo(String),
    /// A project folder.
    Folder(String),
    /// One file, in no project folder.
    File(String),
    /// A site's project page (a Google Doc, a Notion page …): its site group.
    Page(String),
    Domain(String),
    App(String),
}

impl Anchor {
    /// The stable key a suggestion is remembered by (`repo:github.com/acme/widgets`).
    pub fn key(&self) -> String {
        match self {
            Anchor::Repo(v) => format!("repo:{v}"),
            Anchor::Folder(v) => format!("folder:{v}"),
            Anchor::File(v) => format!("file:{v}"),
            Anchor::Page(v) => format!("page:{v}"),
            Anchor::Domain(v) => format!("domain:{v}"),
            Anchor::App(v) => format!("app:{v}"),
        }
    }

    /// A repository or a project folder: a project of its own.
    fn strong(&self) -> bool {
        matches!(self, Anchor::Repo(_) | Anchor::Folder(_))
    }

    /// The rule that recognises this anchor's stretches.
    pub fn rule(&self) -> (RuleKind, String) {
        match self {
            Anchor::Repo(v) => (RuleKind::Repo, v.clone()),
            Anchor::Folder(v) | Anchor::File(v) => (RuleKind::DocPrefix, v.clone()),
            Anchor::Page(v) => (RuleKind::UrlPrefix, v.clone()),
            Anchor::Domain(v) => (RuleKind::Domain, v.clone()),
            Anchor::App(v) => (RuleKind::App, v.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub anchor: Anchor,
    /// For people: a page's or file's title, an app's name.
    pub label: String,
    pub ms: Ms,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedRule {
    pub kind: RuleKind,
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    /// A short stable id for the CLI (`s3f9a1c`), from the anchor.
    pub id: String,
    /// The anchor's key, remembered when it is confirmed or rejected.
    pub anchor: String,
    pub name: String,
    pub mode: Option<Mode>,
    pub total_ms: Ms,
    /// Most time first.
    pub evidence: Vec<Evidence>,
    pub rules: Vec<ProposedRule>,
}

pub struct SuggestInput<'a> {
    /// The window's stretches, classified with the rules confirmed so far.
    pub classified: &'a [Classified],
    pub repos: &'a dyn RepoResolver,
    pub registry: &'a Registry,
    /// Anchor keys of rejected suggestions and of confirmed contexts.
    pub hidden: &'a [String],
    pub tz: &'a dyn TimeZone,
}

/// Folders that hold projects rather than being one.
const CONTAINERS: &[&str] = &[
    "documents",
    "desktop",
    "downloads",
    "code",
    "dev",
    "src",
    "projects",
    "repos",
    "git",
    "github",
    "work",
    "workspace",
    "clients",
    "client",
    "uni",
    "university",
    "school",
    "courses",
    "onedrive",
    "dropbox",
    "google drive",
    "icloud drive",
    "library",
    "pictures",
    "movies",
    "music",
];

/// Sites used for everything: never a context's seed.
const EVERYWHERE: &[&str] = &[
    "google.com",
    "youtube.com",
    "wikipedia.org",
    "reddit.com",
    "x.com",
    "twitter.com",
    "facebook.com",
    "instagram.com",
    "linkedin.com",
    "amazon.com",
    "bing.com",
    "duckduckgo.com",
    "news.ycombinator.com",
    "stackoverflow.com",
    "apple.com",
    "microsoft.com",
];

/// Words that name nothing: never a context's keyword.
const PLAIN_WORDS: &[&str] = &[
    "the", "and", "for", "with", "from", "new", "google", "docs", "sheets", "slides", "doc",
    "sheet", "document", "untitled", "edited", "draft", "final", "copy", "notes", "page",
    "project", "portal", "client", "home", "pull", "request", "issue", "issues", "inbox",
    "meeting", "plan", "lecture", "course", "pdf", "docx", "xlsx", "pptx", "notion", "slack",
    "zoom", "chrome", "safari", "edge", "word", "excel", "mail", "github",
];

/// A user's home folder, from a path: `/Users/<name>`, `/home/<name>` or `C:\Users\<name>`.
fn home_of(path: &str) -> Option<String> {
    let sep = if path.contains('\\') { '\\' } else { '/' };
    let parts: Vec<&str> = path.split(sep).collect();
    for (i, p) in parts.iter().enumerate() {
        if (p.eq_ignore_ascii_case("users") || *p == "home") && i + 1 < parts.len() - 1 {
            return Some(parts[..=i + 1].join(&sep.to_string()));
        }
    }
    None
}

/// The project folder a file is in: under the home folder, its first folder, or its first two
/// when the first only holds projects (`Uni/Algorithms`, `Clients/Globex`). `None` when the
/// file sits in a container itself (`Documents/report.docx`). A path without an extension in
/// its last part is a folder (a terminal's working folder).
pub fn project_folder(path: &str) -> Option<String> {
    let sep = if path.contains('\\') { '\\' } else { '/' };
    let home = home_of(path);
    let base = home.clone().unwrap_or_default();
    let rest = path.get(base.len()..)?.trim_start_matches(sep);
    let mut parts: Vec<&str> = rest.split(sep).filter(|p| !p.is_empty()).collect();
    let last_is_file = parts.last().is_some_and(|l| {
        l.rsplit_once('.')
            .is_some_and(|(s, e)| !s.is_empty() && !e.is_empty())
    });
    if last_is_file {
        parts.pop();
    }
    if home.is_none() && parts.len() < 2 {
        return None;
    }
    let take = match parts.first() {
        Some(first) if CONTAINERS.contains(&first.to_lowercase().as_str()) => 2,
        Some(_) => 1,
        None => return None,
    };
    if parts.len() < take {
        return None;
    }
    let folder = parts[..take].join(&sep.to_string());
    Some(if base.is_empty() {
        format!("{sep}{folder}")
    } else {
        format!("{base}{sep}{folder}")
    })
}

/// A stretch's anchor, from its main item.
pub fn anchor_of(item: &Item, repos: &dyn RepoResolver) -> Anchor {
    if let Some(path) = item.path() {
        return match repos.repo_of(path) {
            Some(r) => match r.id {
                Some(id) => Anchor::Repo(id),
                None => Anchor::Folder(r.root),
            },
            None => match project_folder(path) {
                Some(f) => Anchor::Folder(f),
                None => Anchor::File(path.to_string()),
            },
        };
    }
    if let Some(url) = item.url() {
        let group = site_group(url);
        let host = group.split('/').next().unwrap_or("").to_string();
        if group != host {
            let is_repo_host = matches!(
                host.as_str(),
                "github.com" | "gitlab.com" | "bitbucket.org" | "codeberg.org"
            );
            return if is_repo_host && group.matches('/').count() == 2 {
                Anchor::Repo(group.to_ascii_lowercase())
            } else {
                Anchor::Page(group)
            };
        }
        if let Some(d) = item.domain.as_deref() {
            return Anchor::Domain(d.to_string());
        }
    }
    Anchor::App(item.app.clone())
}

/// A tool or site that serves every context: it never seeds one.
fn everywhere(a: &Anchor, registry: &Registry) -> bool {
    match a {
        Anchor::App(_) => true,
        Anchor::Domain(d) => {
            registry.for_domain(d).is_some()
                || EVERYWHERE
                    .iter()
                    .any(|e| d == e || d.ends_with(&format!(".{e}")))
        }
        _ => false,
    }
}

/// AI chats and browsers are never evidence of one context.
fn never_attached(a: &Anchor, registry: &Registry) -> bool {
    let tool = match a {
        Anchor::App(app) => registry.for_app(app),
        Anchor::Domain(d) => registry.for_domain(d),
        _ => None,
    };
    tool.is_some_and(|t| matches!(t.category, Category::AiChat | Category::Browser))
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !w.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string)
        .collect()
}

/// A short stable id for a suggestion.
pub fn suggestion_id(anchor_key: &str) -> String {
    let h = Sha256::digest(anchor_key.as_bytes());
    format!("s{:02x}{:02x}{:02x}", h[0], h[1], h[2])
}

/// A page's or file's name for people: its main title without the tool's suffix
/// (`Q4 Planning - Google Docs` → `Q4 Planning`).
fn clean_title(title: &str) -> String {
    let t = title.trim();
    for sep in [" - ", " – ", " — ", " | "] {
        if let Some((head, _)) = t.rsplit_once(sep) {
            if !head.trim().is_empty() {
                return head.trim().to_string();
            }
        }
    }
    t.to_string()
}

fn last_part(p: &str) -> String {
    p.rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(p)
        .to_string()
}

fn stem(p: &str) -> String {
    let name = last_part(p);
    match name.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s.to_string(),
        _ => name,
    }
}

struct Info {
    ms: Ms,
    /// Titles by time.
    titles: HashMap<String, Ms>,
    in_hours_ms: Ms,
    placed_ms: Ms,
}

pub fn suggest(input: &SuggestInput) -> Vec<Suggestion> {
    let registry = input.registry;
    // 1. Anchors, their time and titles; the sittings' sequences.
    let mut info: BTreeMap<Anchor, Info> = BTreeMap::new();
    let mut sittings: Vec<Vec<(Anchor, Ms)>> = Vec::new();
    for c in input.classified {
        let a = anchor_of(&c.stretch.item, input.repos);
        let ms = c.stretch.active_ms;
        let e = info.entry(a.clone()).or_insert(Info {
            ms: 0,
            titles: HashMap::new(),
            in_hours_ms: 0,
            placed_ms: 0,
        });
        e.ms += ms;
        if let Some(t) = &c.stretch.item.title {
            *e.titles.entry(t.clone()).or_default() += ms;
        }
        let l = local(input.tz, c.stretch.start);
        if l.weekday < 5 && (9..18).contains(&(l.ms_of_day / 3_600_000)) {
            e.in_hours_ms += ms;
        }
        if c.context_source == Source::Rule {
            e.placed_ms += ms;
        }
        if sittings.len() <= c.stretch.sitting {
            sittings.resize_with(c.stretch.sitting + 1, Vec::new);
        }
        sittings[c.stretch.sitting].push((a, ms));
    }

    // 2. Seeds.
    let seeds: Vec<Anchor> = info
        .iter()
        .filter(|(a, i)| !everywhere(a, registry) && i.ms >= SEED_MIN_MS)
        .map(|(a, _)| a.clone())
        .collect();
    let seed_index: HashMap<&Anchor, usize> =
        seeds.iter().enumerate().map(|(i, a)| (a, i)).collect();

    // 3. Seeds that share changeovers join, two projects never.
    let mut shared: BTreeMap<(usize, usize), Ms> = BTreeMap::new();
    for s in &sittings {
        let seq: Vec<&(Anchor, Ms)> = s
            .iter()
            .filter(|(a, _)| seed_index.contains_key(a))
            .collect();
        for w in seq.windows(2) {
            let (a, b) = (seed_index[&w[0].0], seed_index[&w[1].0]);
            if a != b {
                *shared.entry((a.min(b), a.max(b))).or_default() += w[0].1.min(w[1].1);
            }
        }
    }
    let mut pairs: Vec<((usize, usize), f64)> = shared
        .into_iter()
        .map(|((a, b), ms)| {
            let smaller = info[&seeds[a]].ms.min(info[&seeds[b]].ms).max(1);
            ((a, b), ms as f64 / smaller as f64)
        })
        .filter(|(_, r)| *r >= MERGE_FRAC)
        .collect();
    pairs.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
    let mut cluster: Vec<usize> = (0..seeds.len()).collect();
    fn find(c: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while c[r] != r {
            r = c[r];
        }
        c[i] = r;
        r
    }
    for ((a, b), _) in pairs {
        let (ra, rb) = (find(&mut cluster, a), find(&mut cluster, b));
        if ra == rb {
            continue;
        }
        let strong = (0..seeds.len())
            .filter(|&i| {
                let r = find(&mut cluster, i);
                (r == ra || r == rb) && seeds[i].strong()
            })
            .count();
        if strong <= 1 {
            cluster[rb] = ra;
        }
    }
    let mut members: BTreeMap<usize, Vec<Anchor>> = BTreeMap::new();
    for (i, seed) in seeds.iter().enumerate() {
        let r = find(&mut cluster, i);
        members.entry(r).or_default().push(seed.clone());
    }
    let of_seed: HashMap<Anchor, usize> = members
        .iter()
        .flat_map(|(r, ms)| ms.iter().map(move |a| (a.clone(), *r)))
        .collect();

    // 4. Attach the rest by the clusters they sit next to, in rounds: an app attached in one
    // round counts for the next (Outlook beside Teams beside the forecast).
    let mut member_of: HashMap<Anchor, usize> = of_seed.clone();
    for _round in 0..3 {
        let mut next_to: BTreeMap<Anchor, BTreeMap<usize, Ms>> = BTreeMap::new();
        for s in &sittings {
            for w in s.windows(2) {
                for (x, y) in [(&w[0], &w[1]), (&w[1], &w[0])] {
                    if member_of.contains_key(&x.0) {
                        continue;
                    }
                    if let Some(&c) = member_of.get(&y.0) {
                        *next_to
                            .entry(x.0.clone())
                            .or_default()
                            .entry(c)
                            .or_default() += x.1.min(y.1);
                    }
                }
            }
        }
        let mut attached = false;
        for (x, by) in next_to {
            if never_attached(&x, registry) || info[&x].ms < ATTACH_MIN_MS {
                continue;
            }
            let total: Ms = by.values().sum();
            if let Some((&c, &ms)) = by
                .iter()
                .max_by_key(|(c, ms)| (**ms, std::cmp::Reverse(**c)))
            {
                if total > 0 && ms as f64 >= ATTACH_FRAC * total as f64 {
                    members.get_mut(&c).unwrap().push(x.clone());
                    member_of.insert(x, c);
                    attached = true;
                }
            }
        }
        if !attached {
            break;
        }
    }

    // 5–6. Name, rules, mode; leave out what isn't wanted; rank.
    let title_words = |a: &Anchor| -> BTreeSet<String> {
        info[a]
            .titles
            .keys()
            .flat_map(|t| words(t))
            .map(|w| w.to_lowercase())
            .collect()
    };
    let mut out = Vec::new();
    for anchors in members.values() {
        let total: Ms = anchors.iter().map(|a| info[a].ms).sum();
        let placed: Ms = anchors.iter().map(|a| info[a].placed_ms).sum();
        if total < SUGGESTION_MIN_MS || placed as f64 >= COVERED_FRAC * total as f64 {
            continue;
        }
        // The cluster's own project: its repository or folder, else its seed with the most
        // time (never an app it was only next to).
        let primary = anchors
            .iter()
            .max_by_key(|a| {
                (
                    a.strong(),
                    !everywhere(a, registry),
                    info[*a].ms,
                    std::cmp::Reverse((*a).clone()),
                )
            })
            .unwrap()
            .clone();
        let key = primary.key();
        if input.hidden.contains(&key) {
            continue;
        }
        // A keyword: in two or more of this cluster's anchors' titles, in no other anchor's.
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for a in anchors {
            for w in title_words(a) {
                *count.entry(w).or_default() += 1;
            }
        }
        let outside: BTreeSet<String> = info
            .keys()
            .filter(|a| !anchors.contains(a))
            .flat_map(&title_words)
            .collect();
        let keyword = count
            .into_iter()
            .filter(|(w, n)| *n >= 2 && !outside.contains(w) && !PLAIN_WORDS.contains(&w.as_str()))
            .max_by_key(|(w, n)| (*n, std::cmp::Reverse(w.clone())))
            .map(|(w, _)| {
                // As the titles spell it.
                anchors
                    .iter()
                    .flat_map(|a| info[a].titles.keys())
                    .flat_map(|t| words(t))
                    .find(|x| x.to_lowercase() == w)
                    .unwrap_or(w)
            });
        let main_title = |a: &Anchor| {
            info[a]
                .titles
                .iter()
                .max_by_key(|(t, ms)| (**ms, std::cmp::Reverse((*t).clone())))
                .map(|(t, _)| clean_title(t))
        };
        let label = |a: &Anchor| -> String {
            match a {
                Anchor::Repo(v) | Anchor::Folder(v) => last_part(v),
                Anchor::File(v) => stem(v),
                Anchor::Page(_) => main_title(a).unwrap_or_else(|| a.key()),
                Anchor::Domain(v) => v.clone(),
                Anchor::App(v) => kudu_core::contexts::classify::app_label(v, registry),
            }
        };
        let name = match (&primary, &keyword) {
            (Anchor::Repo(_) | Anchor::Folder(_), _) => label(&primary),
            (_, Some(k)) => k.clone(),
            _ => label(&primary),
        };
        let mut evidence: Vec<Evidence> = anchors
            .iter()
            .map(|a| Evidence {
                anchor: a.clone(),
                label: label(a),
                ms: info[a].ms,
            })
            .collect();
        evidence.sort_by(|a, b| b.ms.cmp(&a.ms).then_with(|| a.anchor.cmp(&b.anchor)));
        let mut rules: Vec<ProposedRule> = evidence
            .iter()
            .map(|e| {
                let (kind, pattern) = e.anchor.rule();
                ProposedRule { kind, pattern }
            })
            .collect();
        if let Some(k) = &keyword {
            rules.push(ProposedRule {
                kind: RuleKind::TitleKeyword,
                pattern: k.clone(),
            });
        }
        out.push(Suggestion {
            id: suggestion_id(&key),
            anchor: key,
            mode: guess_mode(anchors, &info, &name),
            name,
            total_ms: total,
            evidence,
            rules,
        });
    }
    out.sort_by(|a, b| b.total_ms.cmp(&a.total_ms).then_with(|| a.id.cmp(&b.id)));
    out
}

const COURSE_WORDS: &[&str] = &[
    "uni",
    "university",
    "school",
    "course",
    "courses",
    "lecture",
    "lectures",
    "class",
    "homework",
    "assignment",
    "exam",
    "semester",
    "moodle",
    "canvas",
    "blackboard",
    "thesis",
    "master",
    "masters",
];

/// A guess at what a context is to the person; they confirm it or say otherwise.
fn guess_mode(anchors: &[Anchor], info: &BTreeMap<Anchor, Info>, name: &str) -> Option<Mode> {
    let text: String = anchors
        .iter()
        .map(|a| match a {
            Anchor::Repo(v)
            | Anchor::Folder(v)
            | Anchor::File(v)
            | Anchor::Page(v)
            | Anchor::Domain(v)
            | Anchor::App(v) => v.clone(),
        })
        .chain(anchors.iter().flat_map(|a| info[a].titles.keys().cloned()))
        .chain([name.to_string()])
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let has = |list: &[&str]| words(&text).iter().any(|w| list.contains(&w.as_str()));
    if has(COURSE_WORDS) {
        return Some(Mode::Course);
    }
    if anchors.iter().any(|a| match a {
        Anchor::Folder(p) | Anchor::File(p) => p
            .split(['/', '\\'])
            .any(|c| c.eq_ignore_ascii_case("clients") || c.eq_ignore_ascii_case("client")),
        _ => false,
    }) {
        return Some(Mode::Client);
    }
    let total: Ms = anchors.iter().map(|a| info[a].ms).sum();
    let in_hours: Ms = anchors.iter().map(|a| info[a].in_hours_ms).sum();
    let share = in_hours as f64 / total.max(1) as f64;
    if share >= 0.6 {
        Some(Mode::Job)
    } else if share <= 0.3
        && anchors
            .iter()
            .any(|a| matches!(a, Anchor::Repo(_) | Anchor::Folder(_)))
    {
        Some(Mode::SideProject)
    } else {
        None
    }
}

/// Whether a file path is inside a folder anchor (for tests and the dry run).
pub fn in_folder(path: &str, folder: &str) -> bool {
    under(path, folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_folders() {
        assert_eq!(
            project_folder("/Users/maya/Uni/Algorithms/Lecture07.pdf").as_deref(),
            Some("/Users/maya/Uni/Algorithms")
        );
        assert_eq!(
            project_folder("/Users/sam/Clients/Globex/Contract_Draft.docx").as_deref(),
            Some("/Users/sam/Clients/Globex")
        );
        assert_eq!(project_folder("/Users/a/Documents/report.docx"), None);
        assert_eq!(
            project_folder("/Users/a/widgets").as_deref(),
            Some("/Users/a/widgets"),
            "a working folder"
        );
        assert_eq!(
            project_folder(r"C:\Users\alex\Documents\Q3 Forecast.xlsx"),
            None
        );
        assert_eq!(
            project_folder(r"C:\Users\alex\Documents\Budget\Q3.xlsx").as_deref(),
            Some(r"C:\Users\alex\Documents\Budget")
        );
        assert_eq!(project_folder("/Users/a/notes.txt"), None);
    }

    fn classified(start_min: Ms, minutes: Ms, path: &str) -> Classified {
        use kudu_core::contexts::{Stretch, Subject};
        let (start, end) = (start_min * 60_000, (start_min + minutes) * 60_000);
        Classified {
            stretch: Stretch {
                start,
                end,
                active_ms: end - start,
                excluded_ms: 0,
                subject: Subject::File(path.into()),
                item: Item {
                    app: "com.apple.terminal".into(),
                    doc: Some(path.into()),
                    domain: None,
                    title: Some("zsh".into()),
                },
                titles: vec![],
                pieces: vec![(start, end)],
                sitting: 0,
            },
            context: None,
            context_source: Source::None,
            activity: None,
            activity_source: Source::None,
            rule: None,
            generic: false,
            ask_context: false,
            ask_activity: false,
        }
    }

    #[test]
    fn two_repositories_never_join_but_a_page_joins_its_project() {
        use kudu_core::contexts::StaticRepos;
        let repos = StaticRepos(vec![
            ("/Users/a/widgets".into(), "github.com/acme/widgets".into()),
            ("/Users/a/gadgets".into(), "github.com/acme/gadgets".into()),
        ]);
        // Two projects worked on in turn all evening, every switch a long stretch each.
        let mut c = Vec::new();
        for i in 0..8 {
            let path = if i % 2 == 0 {
                "/Users/a/widgets"
            } else {
                "/Users/a/gadgets"
            };
            c.push(classified(i * 20, 20, path));
        }
        let tz = kudu_core::time::FixedOffset::UTC;
        let out = suggest(&SuggestInput {
            classified: &c,
            repos: &repos,
            registry: Registry::builtin(),
            hidden: &[],
            tz: &tz,
        });
        let mut anchors: Vec<&str> = out.iter().map(|s| s.anchor.as_str()).collect();
        anchors.sort();
        assert_eq!(
            anchors,
            vec![
                "repo:github.com/acme/gadgets",
                "repo:github.com/acme/widgets"
            ]
        );
        // A file outside any repository, always beside one of them, joins that one.
        let mut c2 = c.clone();
        for i in 0..4 {
            c2.insert(
                i * 3,
                classified(
                    200 + i as Ms * 20,
                    18,
                    "/Users/a/Documents/widgets-notes.txt",
                ),
            );
        }
        // Rebuild the times in order.
        let mut t = 0;
        for x in c2.iter_mut() {
            let len = x.stretch.end - x.stretch.start;
            x.stretch.start = t;
            x.stretch.end = t + len;
            x.stretch.pieces = vec![(t, t + len)];
            t += len;
        }
        let out = suggest(&SuggestInput {
            classified: &c2,
            repos: &repos,
            registry: Registry::builtin(),
            hidden: &[],
            tz: &tz,
        });
        assert_eq!(
            out.len(),
            2,
            "still two projects: {:?}",
            out.iter().map(|s| &s.anchor).collect::<Vec<_>>()
        );
        // Hidden (rejected or confirmed) anchors aren't proposed again.
        let hidden = vec!["repo:github.com/acme/widgets".to_string()];
        let out = suggest(&SuggestInput {
            classified: &c,
            repos: &repos,
            registry: Registry::builtin(),
            hidden: &hidden,
            tz: &tz,
        });
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn titles_and_ids() {
        assert_eq!(clean_title("Q4 Planning - Google Docs"), "Q4 Planning");
        assert_eq!(clean_title("Acme - Homepage v3"), "Acme");
        assert_eq!(clean_title("Notes"), "Notes");
        let id = suggestion_id("repo:github.com/acme/widgets");
        assert_eq!(id.len(), 7);
        assert_eq!(id, suggestion_id("repo:github.com/acme/widgets"));
    }
}
