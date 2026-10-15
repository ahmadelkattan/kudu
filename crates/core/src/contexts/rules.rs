//! Matching confirmed rules against an item. Deterministic: the same rules (in any order) and
//! the same item always give the same answer.
//!
//! Precedence, most specific first:
//! 1. `Title`: the exact title (a model's answer the person confirmed);
//! 2. the longest match among `DocPrefix`, `UrlPrefix` and `Repo` (a folder, a site's path, a
//!    repository: for a repository, the length of its checkout's folder or of its web path);
//! 3. the longest `TitleKeyword`;
//! 4. the longest `Domain`;
//! 5. `App`.
//!
//! Ties go to the lower rule id (the older rule).

use super::repo::{under, RepoRef};
use super::{url_body, Activity, Item, Rule, RuleKind};

/// How strongly a rule matched: tier first (lower is stronger), then length (longer is
/// stronger), then rule id (lower wins).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Strength {
    tier: u8,
    neg_len: isize,
    id: i64,
}

/// Whether `rule` matches `item`, and how strongly. `repo` is the repository the item's path
/// is in, if any.
fn strength(rule: &Rule, item: &Item, repo: Option<&RepoRef>) -> Option<Strength> {
    let s = |tier: u8, len: usize| {
        Some(Strength {
            tier,
            neg_len: -(len as isize),
            id: rule.id,
        })
    };
    let p = rule.pattern.as_str();
    if p.is_empty() {
        return None;
    }
    match rule.kind {
        RuleKind::Title => (item.title.as_deref() == Some(p)).then(|| s(0, p.len()))?,
        RuleKind::DocPrefix => {
            let doc = item.doc.as_deref()?;
            let hit = if super::is_url(doc) {
                doc.starts_with(p)
            } else {
                under(doc, p)
            };
            hit.then(|| s(1, p.len()))?
        }
        RuleKind::UrlPrefix => {
            let body = url_body(item.url()?);
            url_under(&body, p).then(|| s(1, p.len()))?
        }
        RuleKind::Repo => {
            if let Some(url) = item.url() {
                let body = url_body(url).to_ascii_lowercase();
                return url_under(&body, &p.to_ascii_lowercase()).then(|| s(1, p.len()))?;
            }
            let r = repo?;
            (r.id.as_deref() == Some(p)).then(|| s(1, r.root.len()))?
        }
        RuleKind::TitleKeyword => has_words(item.title.as_deref()?, p).then(|| s(2, p.len()))?,
        RuleKind::Domain => {
            let d = item.domain.as_deref()?;
            let hit = d == p || (d.ends_with(p) && d[..d.len() - p.len()].ends_with('.'));
            hit.then(|| s(3, p.len()))?
        }
        RuleKind::App => (item.app == p).then(|| s(4, p.len()))?,
    }
}

/// `body` (a URL without scheme) is the site path `prefix` or under it.
fn url_under(body: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    body.starts_with(prefix) && matches!(body.as_bytes().get(prefix.len()), None | Some(b'/'))
}

/// `title` holds `phrase` as whole words, ignoring case.
pub fn has_words(title: &str, phrase: &str) -> bool {
    let t = title.to_lowercase();
    let p = phrase.trim().to_lowercase();
    if p.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(i) = t[from..].find(&p) {
        let start = from + i;
        let end = start + p.len();
        let before = t[..start].chars().next_back();
        let after = t[end..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return true;
        }
        from = start + p.chars().next().map(char::len_utf8).unwrap_or(1);
    }
    false
}

/// The strongest rule among `rules` that says something about `item`, where `says` picks the
/// rules that count (those with a context, or with an activity).
fn best<'r>(
    rules: &'r [Rule],
    item: &Item,
    repo: Option<&RepoRef>,
    says: impl Fn(&Rule) -> bool,
) -> Option<&'r Rule> {
    rules
        .iter()
        .filter(|r| says(r))
        .filter_map(|r| strength(r, item, repo).map(|s| (s, r)))
        .min_by_key(|(s, _)| *s)
        .map(|(_, r)| r)
}

/// The context the rules give `item`, and the rule that gave it.
pub fn context_of<'r>(
    rules: &'r [Rule],
    item: &Item,
    repo: Option<&RepoRef>,
) -> Option<(i64, &'r Rule)> {
    best(rules, item, repo, |r| r.context.is_some()).map(|r| (r.context.unwrap(), r))
}

/// The activity type the rules give `item`, and the rule that gave it.
pub fn activity_of<'r>(
    rules: &'r [Rule],
    item: &Item,
    repo: Option<&RepoRef>,
) -> Option<(Activity, &'r Rule)> {
    best(rules, item, repo, |r| r.activity.is_some()).map(|r| (r.activity.unwrap(), r))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::RuleSource;

    fn rule(id: i64, kind: RuleKind, pattern: &str, context: i64) -> Rule {
        Rule {
            id,
            kind,
            pattern: pattern.into(),
            context: Some(context),
            activity: None,
            source: RuleSource::User,
        }
    }

    fn item(app: &str, doc: Option<&str>, domain: Option<&str>, title: Option<&str>) -> Item {
        Item {
            app: app.into(),
            doc: doc.map(Into::into),
            domain: domain.map(Into::into),
            title: title.map(Into::into),
        }
    }

    fn ctx(rules: &[Rule], i: &Item, repo: Option<&RepoRef>) -> Option<i64> {
        context_of(rules, i, repo).map(|(c, _)| c)
    }

    #[test]
    fn precedence_is_title_then_location_then_keyword_then_domain_then_app() {
        let rules = vec![
            rule(1, RuleKind::App, "com.google.chrome", 1),
            rule(2, RuleKind::Domain, "google.com", 2),
            rule(3, RuleKind::TitleKeyword, "algorithms", 3),
            rule(4, RuleKind::UrlPrefix, "docs.google.com/document/d/abc", 4),
            rule(5, RuleKind::Title, "Algorithms notes - Google Docs", 5),
        ];
        let doc = |title: &str, url: &str| {
            item(
                "com.google.chrome",
                Some(url),
                Some("docs.google.com"),
                Some(title),
            )
        };
        let u = "https://docs.google.com/document/d/abc/edit";
        assert_eq!(
            ctx(&rules, &doc("Algorithms notes - Google Docs", u), None),
            Some(5)
        );
        assert_eq!(
            ctx(&rules, &doc("Algorithms - Google Docs", u), None),
            Some(4)
        );
        let other = "https://docs.google.com/document/d/xyz/edit";
        assert_eq!(
            ctx(&rules, &doc("Algorithms - Google Docs", other), None),
            Some(3)
        );
        assert_eq!(
            ctx(&rules, &doc("Budget - Google Docs", other), None),
            Some(2)
        );
        assert_eq!(
            ctx(&rules, &item("com.google.chrome", None, None, None), None),
            Some(1)
        );
        assert_eq!(ctx(&rules, &item("other", None, None, None), None), None);
    }

    #[test]
    fn the_longest_location_wins_and_repos_compare_by_their_folder() {
        let rules = vec![
            rule(1, RuleKind::DocPrefix, "/u/code", 1),
            rule(2, RuleKind::Repo, "github.com/acme/widgets", 2),
            rule(3, RuleKind::DocPrefix, "/u/code/widgets/docs", 3),
        ];
        let repo = RepoRef {
            root: "/u/code/widgets".into(),
            id: Some("github.com/acme/widgets".into()),
        };
        let f = |p: &str| item("code", Some(p), None, None);
        assert_eq!(
            ctx(&rules, &f("/u/code/widgets/src/a.rs"), Some(&repo)),
            Some(2)
        );
        assert_eq!(
            ctx(&rules, &f("/u/code/widgets/docs/a.md"), Some(&repo)),
            Some(3)
        );
        assert_eq!(ctx(&rules, &f("/u/code/other/a.rs"), None), Some(1));
        // The repository's web pages match the same rule.
        let web = item(
            "chrome",
            Some("https://github.com/Acme/Widgets/pull/42"),
            Some("github.com"),
            None,
        );
        assert_eq!(ctx(&rules, &web, None), Some(2));
        let not = item(
            "chrome",
            Some("https://github.com/acme/widgets2"),
            Some("github.com"),
            None,
        );
        assert_eq!(ctx(&rules, &not, None), None);
        // A folder prefix respects separators.
        assert_eq!(ctx(&rules, &f("/u/codex/a.rs"), None), None);
    }

    #[test]
    fn rules_are_deterministic_whatever_their_order() {
        let mut rules = vec![
            rule(7, RuleKind::Domain, "example.com", 1),
            rule(3, RuleKind::Domain, "example.com", 2),
            rule(5, RuleKind::TitleKeyword, "plan", 3),
            rule(9, RuleKind::TitleKeyword, "Q4 plan", 4),
        ];
        let i = item(
            "chrome",
            Some("https://a.example.com/x"),
            Some("a.example.com"),
            Some("The Q4 plan"),
        );
        let want = ctx(&rules, &i, None);
        assert_eq!(want, Some(4), "the longer keyword");
        let j = item("chrome", None, Some("a.example.com"), Some("x"));
        assert_eq!(
            ctx(&rules, &j, None),
            Some(2),
            "a tie goes to the older rule"
        );
        for _ in 0..4 {
            rules.rotate_left(1);
            assert_eq!(ctx(&rules, &i, None), want);
            assert_eq!(ctx(&rules, &j, None), Some(2));
        }
        rules.reverse();
        assert_eq!(ctx(&rules, &i, None), want);
    }

    #[test]
    fn keywords_are_whole_words() {
        assert!(has_words("Acme - Homepage v3", "acme"));
        assert!(has_words("The Q4 Plan", "q4 plan"));
        assert!(!has_words("Acmeville", "acme"));
        assert!(!has_words("planning", "plan"));
        assert!(has_words("plan; plan", "plan"));
        assert!(!has_words("anything", " "));
    }
}
