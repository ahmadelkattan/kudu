//! The activity tables shipped in the binary: what kind of work a stretch was, from its file
//! type, its site, its tool's category in the registry (`tools.json`) or its app.
//!
//! Some answers are **sure**: a terminal is coding, a mail app communication, a call a
//! meeting, whoever the person is. Others are only a **default**: a spreadsheet is usually
//! analysis, but a sheet of invoices is admin; a document is usually writing, but a project
//! plan is planning. The model may refine a default (`classify.rs`); a sure answer stands. A
//! PDF, an AI chat or a browser has no answer at all.

use super::{Activity, Item};
use crate::tools::{Category, Registry};

/// Which table answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    FileType,
    Site,
    Category,
    App,
}

/// How sure a table's answer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Certainty {
    /// The same for everyone: it stands.
    Sure,
    /// What it usually is: the model may refine it.
    Default,
}

/// Activity types a file type, site or category gives only as a default.
fn certainty(a: Activity) -> Certainty {
    match a {
        Activity::Writing | Activity::Analysis | Activity::Planning | Activity::Admin => {
            Certainty::Default
        }
        _ => Certainty::Sure,
    }
}

/// File extensions, lowercase, without the dot.
const FILE_TYPES: &[(Activity, &[&str])] = &[
    (
        Activity::Coding,
        &[
            "rs",
            "py",
            "js",
            "mjs",
            "cjs",
            "ts",
            "tsx",
            "jsx",
            "go",
            "java",
            "kt",
            "kts",
            "swift",
            "c",
            "h",
            "cc",
            "cpp",
            "cxx",
            "hpp",
            "hh",
            "m",
            "mm",
            "cs",
            "fs",
            "rb",
            "php",
            "pl",
            "sh",
            "bash",
            "zsh",
            "fish",
            "ps1",
            "bat",
            "toml",
            "yaml",
            "yml",
            "json",
            "jsonc",
            "lock",
            "sql",
            "html",
            "htm",
            "css",
            "scss",
            "sass",
            "less",
            "vue",
            "svelte",
            "lua",
            "zig",
            "dart",
            "scala",
            "ex",
            "exs",
            "erl",
            "hs",
            "ml",
            "clj",
            "gradle",
            "cmake",
            "mk",
            "dockerfile",
            "proto",
            "graphql",
            "xcodeproj",
            "sln",
            "csproj",
        ],
    ),
    (
        Activity::Writing,
        &[
            "md", "markdown", "txt", "rtf", "doc", "docx", "pages", "odt", "tex", "rst", "org",
            "adoc", "ppt", "pptx", "key", "odp",
        ],
    ),
    (
        Activity::Analysis,
        &[
            "xls", "xlsx", "xlsm", "xlsb", "csv", "tsv", "numbers", "ods", "ipynb", "r", "rmd",
            "sav", "dta", "parquet", "pbix",
        ],
    ),
    (
        Activity::Design,
        &[
            "fig",
            "sketch",
            "psd",
            "ai",
            "xd",
            "afdesign",
            "afphoto",
            "indd",
            "blend",
            "procreate",
        ],
    ),
];

/// Sites: a host (and its subdomains) with an optional path prefix. The longest match wins.
const SITES: &[(&str, Activity)] = &[
    ("github.com", Activity::Coding),
    ("gitlab.com", Activity::Coding),
    ("bitbucket.org", Activity::Coding),
    ("codeberg.org", Activity::Coding),
    ("stackoverflow.com", Activity::Coding),
    ("stackexchange.com", Activity::Coding),
    ("docs.rs", Activity::Coding),
    ("crates.io", Activity::Coding),
    ("npmjs.com", Activity::Coding),
    ("pypi.org", Activity::Coding),
    ("developer.mozilla.org", Activity::Coding),
    ("developer.apple.com", Activity::Coding),
    ("vercel.com", Activity::Coding),
    ("netlify.com", Activity::Coding),
    ("localhost", Activity::Coding),
    ("127.0.0.1", Activity::Coding),
    ("docs.google.com/document", Activity::Writing),
    ("docs.google.com/spreadsheets", Activity::Analysis),
    ("docs.google.com/presentation", Activity::Writing),
    ("docs.google.com/forms", Activity::Admin),
    ("mail.google.com", Activity::Communication),
    ("outlook.live.com", Activity::Communication),
    ("outlook.office.com", Activity::Communication),
    ("calendar.google.com", Activity::Planning),
    ("meet.google.com", Activity::Meetings),
    ("zoom.us", Activity::Meetings),
    ("figma.com", Activity::Design),
    ("canva.com", Activity::Design),
    ("coursera.org", Activity::Learning),
    ("udemy.com", Activity::Learning),
    ("edx.org", Activity::Learning),
    ("khanacademy.org", Activity::Learning),
    ("brilliant.org", Activity::Learning),
    ("instructure.com", Activity::Learning),
    ("wikipedia.org", Activity::Research),
    ("scholar.google.com", Activity::Research),
    ("arxiv.org", Activity::Research),
    ("researchgate.net", Activity::Research),
    ("jstor.org", Activity::Research),
    ("pubmed.ncbi.nlm.nih.gov", Activity::Research),
    ("linear.app", Activity::Planning),
    ("atlassian.net", Activity::Planning),
    ("trello.com", Activity::Planning),
    ("asana.com", Activity::Planning),
    ("clickup.com", Activity::Planning),
    ("monday.com", Activity::Planning),
    ("drive.google.com", Activity::Admin),
    ("dropbox.com", Activity::Admin),
];

/// A host's labels that mark a learning platform wherever it is hosted (a university's own
/// Moodle or Canvas).
const LEARNING_LABELS: &[&str] = &["moodle", "canvas", "blackboard", "brightspace", "lms"];

/// Apps outside the tool registry whose work is always of one kind.
const APPS: &[(&str, Activity)] = &[
    ("com.apple.finder", Activity::Admin),
    ("explorer.exe", Activity::Admin),
    ("com.apple.systempreferences", Activity::Admin),
    ("com.apple.systemsettings", Activity::Admin),
    ("com.apple.activitymonitor", Activity::Admin),
    ("taskmgr.exe", Activity::Admin),
    ("com.apple.appstore", Activity::Admin),
    ("com.apple.archiveutility", Activity::Admin),
    ("com.apple.ical", Activity::Planning),
    ("com.apple.reminders", Activity::Planning),
    ("com.apple.notes", Activity::Writing),
    ("com.apple.textedit", Activity::Writing),
    ("notepad.exe", Activity::Writing),
    ("com.apple.dt.xcode", Activity::Coding),
    ("com.apple.terminal", Activity::Coding),
    ("com.googlecode.iterm2", Activity::Coding),
    ("dev.warp.warp-stable", Activity::Coding),
    ("windowsterminal.exe", Activity::Coding),
    ("cmd.exe", Activity::Coding),
    ("powershell.exe", Activity::Coding),
    ("pwsh.exe", Activity::Coding),
    ("com.apple.mail", Activity::Communication),
    ("com.apple.mobilesms", Activity::Communication),
    ("ru.keepcoder.telegram", Activity::Communication),
    ("net.whatsapp.whatsapp", Activity::Communication),
    ("com.apple.facetime", Activity::Meetings),
];

/// Words in a chat app's window title that mean a call is on.
const MEETING_WORDS: &[&str] = &[
    "meeting", "call", "huddle", "standup", "stand-up", "webinar",
];

fn names_a_meeting(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .any(|w| MEETING_WORDS.contains(&w))
}

fn category_activity(c: Category) -> Option<Activity> {
    Some(match c {
        Category::AiCoding | Category::Code | Category::Terminal => Activity::Coding,
        Category::Docs | Category::Notes | Category::Slides => Activity::Writing,
        Category::Sheets => Activity::Analysis,
        Category::Mail | Category::Chat => Activity::Communication,
        Category::Meetings => Activity::Meetings,
        Category::Calendar | Category::Project => Activity::Planning,
        Category::Design => Activity::Design,
        Category::Storage => Activity::Admin,
        // An AI chat or a browser could be any kind of work.
        Category::AiChat | Category::Browser => return None,
    })
}

/// The file type's activity: the extension of the path's last part (a folder has none).
pub fn file_type(path: &str) -> Option<Activity> {
    let name = path.rsplit(['/', '\\']).next()?;
    let ext = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => {
            // `Dockerfile`, `Makefile`: coding by name.
            let lower = name.to_ascii_lowercase();
            return matches!(lower.as_str(), "dockerfile" | "makefile" | "justfile")
                .then_some(Activity::Coding);
        }
    };
    FILE_TYPES
        .iter()
        .find(|(_, exts)| exts.contains(&ext.as_str()))
        .map(|(a, _)| *a)
}

/// The site's activity, from a URL: the longest matching entry, else a learning platform by
/// its host's labels.
pub fn site(url: &str) -> Option<Activity> {
    let body = super::url_body(url);
    let host = body.split('/').next().unwrap_or("");
    let host_no_port = host.split(':').next().unwrap_or(host);
    let mut best: Option<(usize, Activity)> = None;
    for (pattern, activity) in SITES {
        let (p_host, p_path) = match pattern.find('/') {
            Some(i) => (&pattern[..i], &pattern[i..]),
            None => (*pattern, ""),
        };
        let host_ok = host_no_port == p_host || host_no_port.ends_with(&format!(".{p_host}"));
        let path = &body[host.len()..];
        let path_ok = p_path.is_empty()
            || path == p_path
            || (path.starts_with(p_path) && path[p_path.len()..].starts_with('/'));
        if host_ok && path_ok && best.is_none_or(|(len, _)| pattern.len() > len) {
            best = Some((pattern.len(), *activity));
        }
    }
    best.map(|(_, a)| a).or_else(|| {
        host_no_port
            .split('.')
            .any(|label| LEARNING_LABELS.contains(&label))
            .then_some(Activity::Learning)
    })
}

/// The activity the shipped tables give an item, which table said so, and how sure it is.
pub fn activity(item: &Item, registry: &Registry) -> Option<(Activity, Table, Certainty)> {
    // Finder and the system settings are admin, whatever the file type in front.
    if let Some((_, a)) = APPS
        .iter()
        .find(|(app, a)| *app == item.app && *a == Activity::Admin)
    {
        return Some((*a, Table::App, Certainty::Sure));
    }
    let (a, t) = table_activity(item, registry)?;
    Some((a, t, certainty(a)))
}

/// The tables' answer, before its certainty: a file's type first (a Markdown file in a code
/// editor is writing), then the site, then the tool's category (a page's tool before its
/// browser's), then the app.
fn table_activity(item: &Item, registry: &Registry) -> Option<(Activity, Table)> {
    if let Some(a) = item.path().and_then(file_type) {
        return Some((a, Table::FileType));
    }
    if let Some(a) = item.url().and_then(site) {
        return Some((a, Table::Site));
    }
    if let Some(d) = item.domain.as_deref() {
        if let Some(a) = site(&format!("https://{d}/")) {
            return Some((a, Table::Site));
        }
    }
    let tool = item
        .domain
        .as_deref()
        .and_then(|d| registry.for_domain(d))
        .or_else(|| registry.for_app(&item.app));
    if let Some(tool) = tool {
        // A call in a chat app (Teams, Slack's huddles) is a meeting: its window says so.
        if matches!(tool.category, Category::Chat | Category::Meetings)
            && item.title.as_deref().is_some_and(names_a_meeting)
        {
            return Some((Activity::Meetings, Table::Category));
        }
        // A page's tool decides even when its category has no fixed activity (an AI chat):
        // the browser's category must not answer for the page.
        return category_activity(tool.category).map(|a| (a, Table::Category));
    }
    APPS.iter()
        .find(|(app, _)| *app == item.app)
        .map(|(_, a)| (*a, Table::App))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(app: &str, doc: Option<&str>, domain: Option<&str>) -> Item {
        Item {
            app: app.into(),
            doc: doc.map(Into::into),
            domain: domain.map(Into::into),
            title: None,
        }
    }

    #[test]
    fn file_types_come_first() {
        let r = Registry::builtin();
        let a = |i: &Item| activity(i, r).map(|x| x.0);
        let sure = |i: &Item| activity(i, r).map(|x| x.2);
        assert_eq!(
            a(&item(
                "com.microsoft.vscode",
                Some("/u/a/src/main.rs"),
                None
            )),
            Some(Activity::Coding)
        );
        // A Markdown file in a code editor is writing.
        assert_eq!(
            a(&item("com.microsoft.vscode", Some("/u/a/README.md"), None)),
            Some(Activity::Writing)
        );
        // A folder (a terminal's working directory) has no type: the app decides.
        assert_eq!(
            a(&item("com.apple.terminal", Some("/u/a/widgets"), None)),
            Some(Activity::Coding)
        );
        assert_eq!(
            a(&item(
                "excel.exe",
                Some(r"C:\Users\a\Q3 Forecast.xlsx"),
                None
            )),
            Some(Activity::Analysis)
        );
        // A PDF could be anything.
        assert_eq!(
            a(&item("com.apple.preview", Some("/u/a/x.pdf"), None)),
            None
        );
        // Code is sure; a spreadsheet only usually analysis.
        assert_eq!(
            sure(&item("cursor", Some("/u/a/src/main.rs"), None)),
            Some(Certainty::Sure)
        );
        assert_eq!(
            sure(&item("excel.exe", Some(r"C:\Users\a\Invoices.xlsx"), None)),
            Some(Certainty::Default)
        );
        // Finder is admin whatever it shows.
        assert_eq!(
            activity(&item("com.apple.finder", Some("/u/a/src/main.rs"), None), r),
            Some((Activity::Admin, Table::App, Certainty::Sure))
        );
    }

    #[test]
    fn sites_by_longest_match_then_learning_hosts() {
        assert_eq!(
            site("https://docs.google.com/spreadsheets/d/x/edit"),
            Some(Activity::Analysis)
        );
        assert_eq!(
            site("https://docs.google.com/document/d/x/edit"),
            Some(Activity::Writing)
        );
        assert_eq!(site("https://docs.google.com/"), None);
        assert_eq!(site("https://gist.github.com/a"), Some(Activity::Coding));
        assert_eq!(site("https://notgithub.com/a"), None);
        assert_eq!(
            site("https://moodle.example-uni.edu/course/view.php"),
            Some(Activity::Learning)
        );
        assert_eq!(site("http://localhost:3000/"), Some(Activity::Coding));
    }

    #[test]
    fn a_page_s_tool_answers_before_its_browser() {
        let r = Registry::builtin();
        // An AI chat in Chrome: the page's tool (an AI chat) has no fixed activity, and the
        // browser must not answer for it.
        assert_eq!(
            activity(
                &item(
                    "com.google.chrome",
                    Some("https://chatgpt.com/c/1"),
                    Some("chatgpt.com")
                ),
                r
            ),
            None
        );
        assert_eq!(
            activity(&item("com.tinyspeck.slackmacgap", None, None), r).map(|x| x.0),
            Some(Activity::Communication)
        );
        assert_eq!(
            activity(&item("com.apple.finder", None, None), r),
            Some((Activity::Admin, Table::App, Certainty::Sure))
        );
        // A chat app's window that names a call is a meeting.
        let mut teams = item("ms-teams.exe", None, None);
        teams.title = Some("Teams Meeting - Budget Review".into());
        assert_eq!(activity(&teams, r).map(|x| x.0), Some(Activity::Meetings));
        teams.title = Some("Chat | Budget Review".into());
        assert_eq!(
            activity(&teams, r).map(|x| x.0),
            Some(Activity::Communication)
        );
    }
}
