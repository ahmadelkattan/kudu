//! The classification pass: each stretch gets a context and an activity type, and says where
//! each came from. In order, the first that answers wins:
//!
//! - **context**: a confirmed rule; else the model's cached answer (which may be "none of
//!   them"); else the neighbours;
//! - **activity type**: a confirmed rule; else the shipped tables' sure answer (`builtin.rs`);
//!   else the model's cached answer; else the tables' default; else the neighbours.
//!
//! So a confirmed rule always wins over the model, whenever the model answered. The model is
//! asked (by the batch job, never here) only about stretches the rules leave open whose title
//! says something ([`is_generic`]); a window titled "Claude" or "Zoom Meeting" says nothing
//! about which context it is, and the neighbours place it better.
//!
//! **The neighbour rule.** Stretches still open after that, in a row within one sitting, take
//! the value of the stretches on both sides of them when those agree and the row lasts at most
//! [`NEIGHBOURS_MAX_MS`]; at a sitting's start or end, the one neighbour's value when the row
//! lasts at most [`NEIGHBOURS_EDGE_MS`]. A model's "none of them" is an answer and is kept.
//!
//! **The sitting rule.** Stretches still open after that take their sitting's value when every
//! placed stretch of the sitting agrees on it and those cover at least [`SITTING_MIN_SHARE`] of
//! the sitting's time: an hour in an AI chat whose window says only "Claude", in a sitting
//! otherwise spent in one project's repository, is that project's.

use super::builtin::{self, Certainty};
use super::repo::RepoResolver;
use super::rules;
use super::stretch::Stretch;
use super::{Activity, Answers, Item, Rule, Source};
use crate::tools::Registry;
use crate::Ms;
use serde::{Deserialize, Serialize};

/// A model's answer below this probability is left unused (the neighbours decide): its context,
/// or an activity type nothing else gives.
pub const MIN_P: f32 = 0.5;
/// An activity type the shipped tables give nothing for takes the model's answer from this
/// probability: any answer beats none, but a guess this unsure is worse than the neighbours.
pub const MIN_P_FILL: f32 = 0.3;
/// The model's activity type replaces the tables' default only from this probability.
pub const MIN_P_REFINE: f32 = 0.6;
/// The longest row of open stretches the neighbours on both sides may place.
pub const NEIGHBOURS_MAX_MS: Ms = 30 * 60_000;
/// The longest row at a sitting's edge the one neighbour may place.
pub const NEIGHBOURS_EDGE_MS: Ms = 5 * 60_000;
/// The least share of a sitting its placed stretches must cover for the sitting rule.
pub const SITTING_MIN_SHARE: f64 = 0.25;

pub struct ClassifyInput<'a> {
    pub rules: &'a [Rule],
    /// The model's answers that apply now, by item key (`Store::answers_for`).
    pub answers: &'a Answers,
    pub repos: &'a dyn RepoResolver,
    pub registry: &'a Registry,
    /// Whether any context is confirmed: with none, the model is never asked for one.
    pub have_contexts: bool,
}

/// A stretch with its context and activity type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Classified {
    #[serde(flatten)]
    pub stretch: Stretch,
    /// The context's id.
    pub context: Option<i64>,
    pub context_source: Source,
    pub activity: Option<Activity>,
    pub activity_source: Source,
    /// The id of the rule that gave the context or the activity type, for `why`.
    #[serde(default)]
    pub rule: Option<i64>,
    /// Its title says nothing the model could use.
    pub generic: bool,
    /// The batch job should ask the model for its context / activity type.
    pub ask_context: bool,
    pub ask_activity: bool,
}

/// Words that say nothing about which work a window is: the browser's own words, empty pages,
/// a call's window. With the app's and the site's own names, a title made only of these is
/// [`is_generic`].
const NOTHING_WORDS: &[&str] = &[
    "new",
    "tab",
    "untitled",
    "inbox",
    "home",
    "meeting",
    "call",
    "google",
    "chrome",
    "safari",
    "firefox",
    "edge",
    "brave",
    "arc",
    "window",
    "dashboard",
    "settings",
    "preferences",
    "loading",
    "welcome",
    "sign",
    "log",
    "login",
    "start",
    "page",
    "the",
    "and",
    "for",
    "with",
    "your",
    "you",
    "chat",
    "chats",
    "conversation",
    "conversations",
    "search",
    "results",
    "app",
    "web",
    "desktop",
    "mail",
    "messages",
    "notifications",
    "hidden",
];

/// The words of a display name or id: `com.anthropic.claudefordesktop` → `anthropic`,
/// `claudefordesktop`; `Google Chrome` → `google`, `chrome`.
fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// The app's name for people and the model: the tool registry's name, else the last part of
/// its id (`com.apple.preview` → `preview`, `excel.exe` → `excel`).
pub fn app_label(app: &str, registry: &Registry) -> String {
    if let Some(t) = registry.for_app(app) {
        return t.name.clone();
    }
    let stem = app.strip_suffix(".exe").unwrap_or(app);
    stem.rsplit('.').next().unwrap_or(stem).to_string()
}

/// Whether an item's title says nothing about which work it is: no document path, and no
/// word in its title beyond the app's and the site's own names, numbers and [`NOTHING_WORDS`].
pub fn is_generic(item: &Item, registry: &Registry) -> bool {
    if item.path().is_some() {
        return false;
    }
    let Some(title) = item.title.as_deref() else {
        return true;
    };
    let mut known: Vec<String> = words(&item.app).collect();
    known.extend(words(&app_label(&item.app, registry)));
    if let Some(d) = item.domain.as_deref() {
        known.extend(words(d));
        if let Some(t) = registry.for_domain(d) {
            known.extend(words(&t.name));
        }
    }
    !words(title).any(|w| {
        w.chars().count() >= 3
            && !w.chars().all(|c| c.is_ascii_digit())
            && !NOTHING_WORDS.contains(&w.as_str())
            && !known.contains(&w)
    })
}

/// Classifies stretches (in time order, as `stretches` returns them).
pub fn classify(stretches: Vec<Stretch>, input: &ClassifyInput) -> Vec<Classified> {
    let mut out: Vec<Classified> = stretches
        .into_iter()
        .map(|s| first_pass(s, input))
        .collect();
    neighbours(
        &mut out,
        |c| c.context_source == Source::None,
        |c| c.context,
        |c, v| {
            c.context = Some(v);
            c.context_source = Source::Neighbours;
        },
    );
    neighbours(
        &mut out,
        |c| c.activity_source == Source::None,
        |c| c.activity,
        |c, v| {
            c.activity = Some(v);
            c.activity_source = Source::Neighbours;
        },
    );
    sitting(
        &mut out,
        |c| c.context_source == Source::None,
        |c| c.context,
        |c, v| {
            c.context = Some(v);
            c.context_source = Source::Sitting;
        },
    );
    sitting(
        &mut out,
        |c| c.activity_source == Source::None,
        |c| c.activity,
        |c, v| {
            c.activity = Some(v);
            c.activity_source = Source::Sitting;
        },
    );
    out
}

/// The sitting rule for one field (see the module's doc).
fn sitting<V: Copy + PartialEq>(
    out: &mut [Classified],
    open: impl Fn(&Classified) -> bool,
    value: impl Fn(&Classified) -> Option<V>,
    set: impl Fn(&mut Classified, V),
) {
    let mut i = 0;
    while i < out.len() {
        let s = out[i].stretch.sitting;
        let j = i + out[i..]
            .iter()
            .take_while(|c| c.stretch.sitting == s)
            .count();
        let total: Ms = out[i..j].iter().map(|c| c.stretch.active_ms).sum();
        let mut agreed: Option<V> = None;
        let mut placed: Ms = 0;
        let mut unanimous = true;
        for c in out[i..j].iter().filter(|c| !open(c)) {
            match (value(c), agreed) {
                // A placed "none of them" (the model's) counts against any context.
                (None, _) => unanimous = false,
                (Some(v), None) => agreed = Some(v),
                (Some(v), Some(a)) if v != a => unanimous = false,
                _ => {}
            }
            placed += c.stretch.active_ms;
        }
        if let Some(v) = agreed.filter(|_| unanimous) {
            if placed as f64 >= SITTING_MIN_SHARE * total.max(1) as f64 {
                for c in out[i..j].iter_mut().filter(|c| open(c)) {
                    set(c, v);
                }
            }
        }
        i = j;
    }
}

fn first_pass(stretch: Stretch, input: &ClassifyInput) -> Classified {
    let item = &stretch.item;
    let repo = item.path().and_then(|p| input.repos.repo_of(p));
    let answer = input.answers.get(&item.key());
    let generic = is_generic(item, input.registry);
    let mut rule_id = None;

    let (context, context_source) = match rules::context_of(input.rules, item, repo.as_ref()) {
        Some((c, r)) => {
            rule_id = Some(r.id);
            (Some(c), Source::Rule)
        }
        None => match answer.and_then(|a| a.context.filter(|_| a.p_context >= MIN_P)) {
            Some(c) => (c, Source::Cache),
            None => (None, Source::None),
        },
    };
    let (activity, activity_source) = match rules::activity_of(input.rules, item, repo.as_ref()) {
        Some((a, r)) => {
            rule_id = rule_id.or(Some(r.id));
            (Some(a), Source::Rule)
        }
        None => {
            let table = builtin::activity(item, input.registry);
            let cached = |min: f32| answer.and_then(|a| a.activity.filter(|_| a.p_activity >= min));
            match table {
                Some((a, _, Certainty::Sure)) => (Some(a), Source::Builtin),
                Some((a, _, Certainty::Default)) => match cached(MIN_P_REFINE) {
                    Some(m) => (Some(m), Source::Cache),
                    None => (Some(a), Source::Builtin),
                },
                None => match cached(MIN_P_FILL) {
                    Some(m) => (Some(m), Source::Cache),
                    None => (None, Source::None),
                },
            }
        }
    };
    // The model may refine a default; a sure answer, or a rule, stands.
    let activity_open = match activity_source {
        Source::None => true,
        Source::Builtin => {
            builtin::activity(item, input.registry).is_some_and(|(_, _, c)| c == Certainty::Default)
        }
        _ => false,
    };
    let asked_context = answer.is_some_and(|a| a.context.is_some());
    let asked_activity = answer.is_some_and(|a| a.activity.is_some());
    Classified {
        ask_context: context_source == Source::None
            && !asked_context
            && !generic
            && input.have_contexts,
        ask_activity: activity_open && !asked_activity && !generic,
        stretch,
        context,
        context_source,
        activity,
        activity_source,
        rule: rule_id,
        generic,
    }
}

/// The neighbour rule for one field: `open` says a stretch is still open, `value` reads a
/// placed one's value (`None`: it has none to give), `set` places an open one.
fn neighbours<V: Copy + PartialEq>(
    out: &mut [Classified],
    open: impl Fn(&Classified) -> bool,
    value: impl Fn(&Classified) -> Option<V>,
    set: impl Fn(&mut Classified, V),
) {
    let mut i = 0;
    while i < out.len() {
        if !open(&out[i]) {
            i += 1;
            continue;
        }
        // The row of open stretches from i, within one sitting.
        let sitting = out[i].stretch.sitting;
        let mut j = i;
        let mut row_ms = 0;
        while j < out.len() && out[j].stretch.sitting == sitting && open(&out[j]) {
            row_ms += out[j].stretch.active_ms;
            j += 1;
        }
        let before = (i > 0 && out[i - 1].stretch.sitting == sitting).then(|| value(&out[i - 1]));
        let after = (j < out.len() && out[j].stretch.sitting == sitting).then(|| value(&out[j]));
        let placed = match (before, after) {
            (Some(b), Some(a)) if row_ms <= NEIGHBOURS_MAX_MS && b == a => b,
            (Some(v), None) | (None, Some(v)) if row_ms <= NEIGHBOURS_EDGE_MS => v,
            _ => None,
        };
        if let Some(v) = placed {
            for c in &mut out[i..j] {
                set(c, v);
            }
        }
        i = j;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::repo::NoRepos;
    use crate::contexts::stretch::Subject;
    use crate::contexts::{Answer, RuleKind, RuleSource};
    use std::collections::HashMap;

    const M: Ms = 60_000;

    fn stretch(start_min: Ms, minutes: Ms, sitting: usize, item: Item) -> Stretch {
        let (start, end) = (start_min * M, (start_min + minutes) * M);
        Stretch {
            start,
            end,
            active_ms: end - start,
            excluded_ms: 0,
            subject: Subject::App(item.app.clone()),
            titles: item.title.clone().into_iter().collect(),
            item,
            pieces: vec![(start, end)],
            sitting,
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

    fn run(stretches: Vec<Stretch>, rules: &[Rule], answers: &Answers) -> Vec<Classified> {
        classify(
            stretches,
            &ClassifyInput {
                rules,
                answers,
                repos: &NoRepos,
                registry: Registry::builtin(),
                have_contexts: true,
            },
        )
    }

    #[test]
    fn generic_titles_say_nothing() {
        let r = Registry::builtin();
        let g = |app: &str, domain: Option<&str>, title: Option<&str>| {
            is_generic(&item(app, None, domain, title), r)
        };
        assert!(g("com.anthropic.claudefordesktop", None, Some("Claude")));
        assert!(g("com.google.chrome", Some("chatgpt.com"), Some("ChatGPT")));
        assert!(g("us.zoom.xos", None, Some("Zoom Meeting")));
        assert!(g("com.apple.mail", None, Some("Inbox (12) - Mail")));
        assert!(g("com.google.chrome", None, None));
        assert!(!g(
            "com.tinyspeck.slackmacgap",
            None,
            Some("Slack | #eng-general")
        ));
        assert!(!g(
            "com.google.chrome",
            Some("docs.google.com"),
            Some("Q4 Budget - Google Sheets")
        ));
        // A file always says something.
        assert!(!is_generic(
            &item("com.apple.preview", Some("/u/x.pdf"), None, None),
            r
        ));
    }

    #[test]
    fn a_confirmed_rule_always_wins_over_the_model() {
        let i = item(
            "com.google.chrome",
            Some("https://docs.google.com/document/d/a/edit"),
            Some("docs.google.com"),
            Some("Algorithms notes"),
        );
        let mut answers: Answers = HashMap::new();
        answers.insert(
            i.key(),
            Answer {
                context: Some(Some(9)),
                p_context: 0.99,
                activity: Some(Activity::Research),
                p_activity: 0.99,
            },
        );
        // Without a rule, the model's answer is used.
        let c = run(vec![stretch(0, 10, 0, i.clone())], &[], &answers);
        assert_eq!(
            (c[0].context, c[0].context_source),
            (Some(9), Source::Cache)
        );
        // The model refines the shipped table's default (a document is usually writing).
        assert_eq!(
            (c[0].activity, c[0].activity_source),
            (Some(Activity::Research), Source::Cache)
        );
        // A confirmed rule wins over the cached answer.
        let rules = [rule(1, RuleKind::TitleKeyword, "algorithms", 3)];
        let c = run(vec![stretch(0, 10, 0, i.clone())], &rules, &answers);
        assert_eq!((c[0].context, c[0].context_source), (Some(3), Source::Rule));
        assert!(!c[0].ask_context);
        // A sure table answer stands whatever the model says: a terminal is coding.
        let term = item("com.apple.terminal", Some("/u/widgets"), None, Some("zsh"));
        answers.insert(
            term.key(),
            Answer {
                context: None,
                p_context: 0.0,
                activity: Some(Activity::Writing),
                p_activity: 0.99,
            },
        );
        let c = run(vec![stretch(0, 10, 0, term)], &[], &answers);
        assert_eq!(
            (c[0].activity, c[0].activity_source),
            (Some(Activity::Coding), Source::Builtin)
        );
        // A low-confidence answer is left unused, and not asked again.
        answers.get_mut(&i.key()).unwrap().p_context = 0.3;
        let c = run(vec![stretch(0, 10, 0, i)], &[], &answers);
        assert_eq!(c[0].context_source, Source::None);
        assert!(!c[0].ask_context);
    }

    #[test]
    fn the_model_is_asked_only_about_open_informative_stretches() {
        let answers = HashMap::new();
        let rules = [rule(1, RuleKind::App, "com.tinyspeck.slackmacgap", 1)];
        let c = run(
            vec![
                stretch(
                    0,
                    10,
                    0,
                    item(
                        "com.google.chrome",
                        Some("https://ex.com/q"),
                        Some("ex.com"),
                        Some("Quarterly roadmap"),
                    ),
                ),
                stretch(
                    10,
                    10,
                    0,
                    item("com.anthropic.claudefordesktop", None, None, Some("Claude")),
                ),
                stretch(
                    20,
                    10,
                    0,
                    item(
                        "com.tinyspeck.slackmacgap",
                        None,
                        None,
                        Some("Slack | #eng"),
                    ),
                ),
            ],
            &rules,
            &answers,
        );
        assert!(c[0].ask_context && c[0].ask_activity);
        assert!(c[1].generic && !c[1].ask_context && !c[1].ask_activity);
        assert!(
            !c[2].ask_context && !c[2].ask_activity,
            "a rule and the tables placed it"
        );
    }

    #[test]
    fn neighbours_place_what_is_between_two_agreeing_stretches() {
        let rules = [
            rule(1, RuleKind::DocPrefix, "/u/code/widgets", 1),
            rule(2, RuleKind::DocPrefix, "/u/Uni", 2),
        ];
        let code = || item("cursor", Some("/u/code/widgets/a.rs"), None, Some("a.rs"));
        let uni = || item("preview", Some("/u/Uni/l7.pdf"), None, Some("l7.pdf"));
        let claude = || item("com.anthropic.claudefordesktop", None, None, Some("Claude"));
        let answers = HashMap::new();
        let c = run(
            vec![
                stretch(0, 20, 0, code()),
                stretch(20, 5, 0, claude()), // between two code stretches
                stretch(25, 20, 0, code()),
                stretch(45, 5, 0, claude()), // between code and the course: stays open
                stretch(50, 20, 0, uni()),
                stretch(70, 4, 0, claude()), // the sitting's end, 4 min: the course
                stretch(80, 4, 1, claude()), // a sitting of its own: nothing, ever
            ],
            &rules,
            &answers,
        );
        let got: Vec<_> = c.iter().map(|c| (c.context, c.context_source)).collect();
        assert_eq!(
            got,
            vec![
                (Some(1), Source::Rule),
                (Some(1), Source::Neighbours),
                (Some(1), Source::Rule),
                (None, Source::None),
                (Some(2), Source::Rule),
                (Some(2), Source::Neighbours),
                (None, Source::None),
            ]
        );
        // The activity type too: Claude between two coding stretches is coding.
        assert_eq!(c[1].activity, Some(Activity::Coding));
        assert_eq!(c[1].activity_source, Source::Neighbours);
    }

    #[test]
    fn a_model_none_is_kept_and_long_rows_stay_open() {
        let rules = [rule(1, RuleKind::DocPrefix, "/u/code", 1)];
        let code = || item("cursor", Some("/u/code/a.rs"), None, Some("a.rs"));
        let shop = item(
            "com.google.chrome",
            Some("https://shop.example/x"),
            Some("shop.example"),
            Some("Running shoes"),
        );
        let mut answers: Answers = HashMap::new();
        answers.insert(
            shop.key(),
            Answer {
                context: Some(None),
                p_context: 0.9,
                activity: Some(Activity::Other),
                p_activity: 0.9,
            },
        );
        let c = run(
            vec![
                stretch(0, 10, 0, code()),
                stretch(10, 5, 0, shop),
                stretch(15, 10, 0, code()),
            ],
            &rules,
            &answers,
        );
        assert_eq!((c[1].context, c[1].context_source), (None, Source::Cache));
        let long = item("x", None, None, Some("Something long"));
        let c = run(
            vec![
                stretch(0, 10, 0, code()),
                stretch(10, 31, 0, long.clone()),
                stretch(41, 10, 0, code()),
            ],
            &rules,
            &HashMap::new(),
        );
        assert_eq!(
            c[1].context_source,
            Source::Sitting,
            "over 30 minutes: not the neighbours"
        );
        // A sitting whose placed stretches don't all agree leaves it open.
        let c = run(
            vec![
                stretch(0, 10, 0, code()),
                stretch(10, 31, 0, long.clone()),
                stretch(
                    41,
                    10,
                    0,
                    item("y", Some("/elsewhere/a.rs"), None, Some("a.rs")),
                ),
            ],
            &[
                rule(1, RuleKind::DocPrefix, "/u/code", 1),
                rule(2, RuleKind::DocPrefix, "/elsewhere", 2),
            ],
            &HashMap::new(),
        );
        assert_eq!(c[1].context_source, Source::None);
    }

    #[test]
    fn a_sitting_spent_in_one_context_places_its_open_stretches() {
        let rules = [rule(1, RuleKind::Repo, "github.com/acme/widgets", 1)];
        let term = || {
            item(
                "com.apple.terminal",
                Some("/u/widgets"),
                None,
                Some("widgets — zsh"),
            )
        };
        let claude = || item("com.anthropic.claudefordesktop", None, None, Some("Claude"));
        let repos = crate::contexts::StaticRepos(vec![(
            "/u/widgets".into(),
            "github.com/acme/widgets".into(),
        )]);
        let classify_with = |stretches: Vec<Stretch>| {
            classify(
                stretches,
                &ClassifyInput {
                    rules: &rules,
                    answers: &HashMap::new(),
                    repos: &repos,
                    registry: Registry::builtin(),
                    have_contexts: true,
                },
            )
        };
        // An hour in Claude, then the repository: the hour is the repository's project.
        let c = classify_with(vec![
            stretch(0, 60, 0, claude()),
            stretch(60, 25, 0, term()),
        ]);
        assert_eq!(
            (c[0].context, c[0].context_source),
            (Some(1), Source::Sitting)
        );
        assert_eq!(
            c[0].activity,
            Some(Activity::Coding),
            "the terminal's activity too"
        );
        // Too little placed time in the sitting (under a quarter): left open.
        let c = classify_with(vec![
            stretch(0, 60, 0, claude()),
            stretch(60, 10, 0, term()),
        ]);
        assert_eq!(c[0].context_source, Source::None);
    }
}
