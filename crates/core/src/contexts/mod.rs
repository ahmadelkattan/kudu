//! Contexts and activity types (I5): which part of a person's life each stretch of work belongs
//! to (day job, side project, course, client) and what kind of work it was (coding, writing …).
//! The spec is `docs/CONTEXTS.md`.
//!
//! Everything here is deterministic and cheap: confirmed rules, the shipped activity tables,
//! the model's cached answers and the neighbour rule. The model itself never runs here; a batch
//! job outside the daemon asks it about what the rules can't place, and its answers come back
//! through the daemon into the cache (`Store::put_answers`).

pub mod builtin;
pub mod classify;
pub mod repo;
pub mod rules;
pub mod stretch;

pub use classify::{classify, Classified, ClassifyInput};
pub use repo::{FsRepos, NoRepos, RepoRef, RepoResolver, StaticRepos};
pub use stretch::{stretches, Stretch, Subject};

use serde::{Deserialize, Serialize};

/// What kind of work a stretch was. The list is fixed (the tool layer's "preferred for" rests
/// on it); `Other` is a real answer, not "unknown".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Coding,
    Writing,
    Analysis,
    Design,
    Communication,
    Meetings,
    Research,
    Planning,
    Learning,
    Admin,
    Other,
}

impl Activity {
    pub const ALL: [Activity; 11] = [
        Activity::Coding,
        Activity::Writing,
        Activity::Analysis,
        Activity::Design,
        Activity::Communication,
        Activity::Meetings,
        Activity::Research,
        Activity::Planning,
        Activity::Learning,
        Activity::Admin,
        Activity::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Activity::Coding => "coding",
            Activity::Writing => "writing",
            Activity::Analysis => "analysis",
            Activity::Design => "design",
            Activity::Communication => "communication",
            Activity::Meetings => "meetings",
            Activity::Research => "research",
            Activity::Planning => "planning",
            Activity::Learning => "learning",
            Activity::Admin => "admin",
            Activity::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Activity> {
        let s = s.trim().to_ascii_lowercase();
        Activity::ALL.into_iter().find(|a| a.as_str() == s)
    }
}

impl std::fmt::Display for Activity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a context is to the person, for later features (weekly updates for a job, timesheets
/// for a client). Optional.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Job,
    SideProject,
    Course,
    Client,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Job, Mode::SideProject, Mode::Course, Mode::Client];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Job => "job",
            Mode::SideProject => "side_project",
            Mode::Course => "course",
            Mode::Client => "client",
        }
    }

    /// Accepts `side_project`, `side-project` and `side project`.
    pub fn parse(s: &str) -> Option<Mode> {
        let s = s.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        Mode::ALL.into_iter().find(|m| m.as_str() == s)
    }

    /// For people and the model's prompt.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Job => "job",
            Mode::SideProject => "side project",
            Mode::Course => "course",
            Mode::Client => "client",
        }
    }
}

/// A confirmed context. Until the person confirms one, nothing is labelled with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub id: i64,
    pub name: String,
    pub mode: Option<Mode>,
    /// The suggestion it was confirmed from (its anchor), so that one isn't proposed again.
    #[serde(default)]
    pub anchor: Option<String>,
}

/// How a rule recognises a stretch. Precedence (`rules.rs`): `Title`, then the longest of
/// `DocPrefix`, `UrlPrefix` and `Repo`, then the longest `TitleKeyword`, then the longest
/// `Domain`, then `App`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    /// The app id.
    App,
    /// The start of a document's path (a folder) or of its URL, as stored.
    DocPrefix,
    /// A site and the start of its path, without scheme or `www.`: `github.com/acme/widgets`.
    UrlPrefix,
    /// A git repository, by its remote (`github.com/acme/widgets`): a local checkout anywhere
    /// on disk and the repository's pages on the web both match.
    Repo,
    /// A domain and its subdomains.
    Domain,
    /// A word or phrase in the title, whole words, any case.
    TitleKeyword,
    /// The exact title: a model's answer the person confirmed.
    Title,
}

impl RuleKind {
    pub const ALL: [RuleKind; 7] = [
        RuleKind::App,
        RuleKind::DocPrefix,
        RuleKind::UrlPrefix,
        RuleKind::Repo,
        RuleKind::Domain,
        RuleKind::TitleKeyword,
        RuleKind::Title,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            RuleKind::App => "app",
            RuleKind::DocPrefix => "doc_prefix",
            RuleKind::UrlPrefix => "url_prefix",
            RuleKind::Repo => "repo",
            RuleKind::Domain => "domain",
            RuleKind::TitleKeyword => "title_keyword",
            RuleKind::Title => "title",
        }
    }

    pub fn parse(s: &str) -> Option<RuleKind> {
        let s = s.trim().to_ascii_lowercase().replace('-', "_");
        RuleKind::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Where a rule came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSource {
    /// Evidence of a suggestion the person confirmed.
    Suggested,
    /// Typed by the person (`contexts rules add`).
    User,
    /// A model's answer the person confirmed.
    Answer,
}

impl RuleSource {
    pub fn as_str(self) -> &'static str {
        match self {
            RuleSource::Suggested => "suggested",
            RuleSource::User => "user",
            RuleSource::Answer => "answer",
        }
    }

    pub fn parse(s: &str) -> Option<RuleSource> {
        [RuleSource::Suggested, RuleSource::User, RuleSource::Answer]
            .into_iter()
            .find(|r| r.as_str() == s)
    }
}

/// A confirmed rule: a pattern and what it says, a context, an activity type, or both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: i64,
    pub kind: RuleKind,
    pub pattern: String,
    /// The context's id.
    pub context: Option<i64>,
    pub activity: Option<Activity>,
    pub source: RuleSource,
}

/// Where a stretch's context or activity type came from. The eval reports accuracy by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A confirmed rule.
    Rule,
    /// The activity tables shipped in the binary (file type, site, tool category, app).
    Builtin,
    /// A model's answer from an earlier job, in the cache.
    Cache,
    /// A model's answer from this job.
    Model,
    /// The stretches around it, in the same sitting.
    Neighbours,
    /// Its sitting: every placed stretch of it agreed.
    Sitting,
    /// Nothing placed it.
    None,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Rule => "rule",
            Source::Builtin => "builtin",
            Source::Cache => "cache",
            Source::Model => "model",
            Source::Neighbours => "neighbours",
            Source::Sitting => "sitting",
            Source::None => "none",
        }
    }
}

/// What a stretch is classified from: its main app, document, site and title, as stored (so
/// already redacted).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Item {
    pub app: String,
    #[serde(default)]
    pub doc: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

impl Item {
    /// The cache key's text: app, document and title. Only ever hashed with the store's salt
    /// before it is stored (`Store::answer_key`).
    pub fn key(&self) -> String {
        format!(
            "{}\u{1f}{}\u{1f}{}",
            self.app,
            self.doc.as_deref().unwrap_or(""),
            self.title.as_deref().unwrap_or("")
        )
    }

    /// The document, if it is a web address.
    pub fn url(&self) -> Option<&str> {
        self.doc.as_deref().filter(|d| is_url(d))
    }

    /// The document, if it is a file or folder path.
    pub fn path(&self) -> Option<&str> {
        self.doc.as_deref().filter(|d| !is_url(d))
    }
}

/// Whether a stored document is a web address (it has a scheme) rather than a path.
pub fn is_url(doc: &str) -> bool {
    match doc.find("://") {
        Some(i) => {
            i > 1
                && doc[..i]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+')
        }
        None => doc.starts_with("about:") || doc.starts_with("chrome:"),
    }
}

/// A URL without its scheme and one leading `www.`, with the host lowercased:
/// `https://www.GitHub.com/a/b` → `github.com/a/b`.
pub fn url_body(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    format!("{host}{path}")
}

/// A model's cached answer about one item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// `Some(Some(id))`: that context; `Some(None)`: none of them; `None`: not asked.
    pub context: Option<Option<i64>>,
    pub p_context: f32,
    pub activity: Option<Activity>,
    pub p_activity: f32,
}

/// The cache's answers that apply now, by the item's key text.
pub type Answers = std::collections::HashMap<String, Answer>;
