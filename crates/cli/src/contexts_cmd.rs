//! The commands of I5: `contexts`, `classify`, `label`, `eval` and `model` (docs/CONTEXTS.md).
//! Everything that changes the store goes through the daemon when it runs (the single writer),
//! else through the same handler on the store opened here. The model runs only here, in its
//! sidecar, never in the daemon.

use super::*;
use kudu_classify::eval::{self, Truth};
use kudu_classify::job;
use kudu_classify::label::{self, Effect, Session};
use kudu_classify::model::{self, Sidecar, MODEL};
use kudu_classify::persona;
use kudu_classify::power::{self, Trigger};
use kudu_classify::suggest::{self, Anchor, SuggestInput, Suggestion};
use kudu_core::contexts::{
    self, Activity, Answer, Classified, ClassifyInput, Context, FsRepos, Mode, Rule, RuleKind,
    RuleSource, Source,
};
use kudu_core::store::Label;
use kudu_core::tools::Registry;
use kudu_daemon::contexts::{answers_value, ContextsRequest, ContextsState, NewRule};
use std::collections::HashSet;

/// How far back `contexts suggest` looks.
pub const SUGGEST_DAYS: i64 = 14;

// -------------------------------------------------------------------------------------------
// Reaching the store.

/// One contexts request, through the daemon or on the store opened here.
pub fn ctx(cli: &Cli, a: &mut Access, req: ContextsRequest) -> CliResult<serde_json::Value> {
    match a {
        Access::Daemon(c) => call(c, Request::Contexts(req)),
        Access::Direct(d) => {
            let host = resolve_host(cli, &d.store)?;
            Ok(kudu_daemon::contexts::handle(&mut d.store, &host, req)?)
        }
    }
}

fn state(cli: &Cli, a: &mut Access) -> CliResult<ContextsState> {
    Ok(serde_json::from_value(ctx(
        cli,
        a,
        ContextsRequest::State,
    )?)?)
}

/// The time zone days are counted in: the OS's with a daemon, the store's otherwise.
fn zone_of(a: &Access) -> CliResult<Box<dyn TimeZone>> {
    match a {
        Access::Daemon(_) => Ok(Box::new(LocalZone)),
        Access::Direct(d) => Ok(tz_and_config(&d.store)?.0),
    }
}

fn classify_range(cli: &Cli, a: &mut Access, from_ms: Ms, to_ms: Ms) -> CliResult<Vec<Classified>> {
    Ok(serde_json::from_value(ctx(
        cli,
        a,
        ContextsRequest::Classify {
            from_ms,
            to_ms,
            host: cli.host.clone(),
        },
    )?)?)
}

/// `--day`, or `--from`/`--to` (inclusive), as local dates.
fn dates(
    tz: &dyn TimeZone,
    day: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
    days: Option<&str>,
) -> CliResult<Vec<Date>> {
    if let Some(list) = days {
        return list
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(|s| parse_day(tz, s.trim()))
            .collect();
    }
    if let Some(d) = day {
        return Ok(vec![parse_day(tz, d)?]);
    }
    match (from, to) {
        (Some(f), Some(t)) => {
            let (f, t) = (parse_day(tz, f)?, parse_day(tz, t)?);
            if t.days() < f.days() {
                return Err("--to is before --from".into());
            }
            Ok((f.days()..=t.days()).map(Date::from_days).collect())
        }
        (None, None) => Ok(vec![local(tz, now_ms()).date]),
        _ => Err("--from and --to go together".into()),
    }
}

fn hm(ms: Ms) -> String {
    let m = ms / 60_000;
    format!("{}:{:02}", m / 60, m % 60)
}

fn pct(part: Ms, whole: Ms) -> String {
    format!("{:.1}%", part as f64 * 100.0 / whole.max(1) as f64)
}

fn context_name(contexts: &[Context], id: Option<i64>) -> String {
    id.and_then(|id| contexts.iter().find(|c| c.id == id))
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "—".into())
}

// -------------------------------------------------------------------------------------------
// The model's batch job.

/// What the job may do.
pub struct JobOptions {
    pub trigger: Trigger,
    /// Download the model on first use (never in the automatic job).
    pub download: bool,
    /// Stop when the person comes back (the automatic job).
    pub stop_when_active: bool,
}

/// Runs the model on what the rules left open in `classified` and stores its answers. Returns
/// the job's report, or why the model didn't run (rules still apply).
pub fn run_model(
    cli: &Cli,
    a: &mut Access,
    classified: &[Classified],
    opts: &JobOptions,
    say: &mut dyn FnMut(&str),
) -> CliResult<Result<(job::JobReport, HashSet<String>), String>> {
    let st = state(cli, a)?;
    if !st.model_enabled {
        return Ok(Err("the model is off (`model on` turns it on)".into()));
    }
    let queries = job::queries(classified, &st.contexts);
    if queries.is_empty() {
        return Ok(Err(
            "nothing for the model: the rules placed everything".into()
        ));
    }
    if let Err(why) = power::may_run(opts.trigger, power::current(), power::BATTERY_MIN_PERCENT) {
        return Ok(Err(why));
    }
    let Some(bin) = model::sidecar_path() else {
        return Ok(Err(format!(
            "the model sidecar isn't installed beside this binary ({}): rules only",
            kudu_brand::MODEL_BIN
        )));
    };
    let file = match std::env::var_os(kudu_brand::ENV_MODEL) {
        // A development model, used as it is.
        Some(p) => std::path::PathBuf::from(p),
        None => {
            let Some(dir) = model::models_dir() else {
                return Ok(Err("no folder for the model".into()));
            };
            let path = dir.join(MODEL.file);
            if !path.exists() && !opts.download {
                return Ok(Err("the model isn't downloaded yet".into()));
            }
            match model::ensure_model(&MODEL, &dir, &model::Curl, say) {
                Ok(p) => p,
                Err(e) => return Ok(Err(e)),
            }
        }
    };
    say(&format!(
        "asking the model about {} item{} the rules left open",
        queries.len(),
        if queries.len() == 1 { "" } else { "s" }
    ));
    let sidecar = match Sidecar::start(model::sidecar_command(&bin, &file)) {
        Ok(s) => s,
        Err(e) => return Ok(Err(e)),
    };
    let mut asked = 0usize;
    let mut keep_going = || {
        asked += 1;
        if !asked.is_multiple_of(10) {
            return true;
        }
        if power::may_run(opts.trigger, power::current(), power::BATTERY_MIN_PERCENT).is_err() {
            return false;
        }
        if opts.stop_when_active {
            if let Access::Daemon(c) = a {
                if let Ok(v) = call(c, Request::Status) {
                    if v["idle"].as_bool() == Some(false) {
                        return false;
                    }
                }
            }
        }
        true
    };
    let (answers, report) = match job::ask(
        sidecar,
        &queries,
        &st.contexts,
        &st.rules,
        Registry::builtin(),
        &mut keep_going,
    ) {
        Ok(x) => x,
        Err(e) => return Ok(Err(e)),
    };
    let fresh: HashSet<String> = answers.iter().map(|(k, _)| k.clone()).collect();
    ctx(
        cli,
        a,
        ContextsRequest::PutAnswers {
            model: MODEL.name.into(),
            answers: answers_value(&answers),
        },
    )?;
    let summary = serde_json::json!({
        "at_ms": now_ms(),
        "trigger": match opts.trigger { Trigger::Auto => "auto", Trigger::Manual => "manual" },
        "asked": report.asked,
        "answered": report.answered,
        "ask_ms": report.ask_ms,
        "peak_rss_bytes": report.sidecar.as_ref().and_then(|s| s.peak_rss_bytes),
        "cpu_ms": report.sidecar.as_ref().and_then(|s| s.cpu_ms),
        "stopped_early": report.stopped_early,
    });
    ctx(cli, a, ContextsRequest::JobDone { summary })?;
    Ok(Ok((report, fresh)))
}

fn print_job(report: &job::JobReport) {
    let s = report.sidecar.clone().unwrap_or_default();
    println!(
        "model: {} asked, {} answered in {:.1} s; peak memory {}, CPU {:.1} s; the sidecar exited{}",
        report.asked,
        report.answered,
        s.wall_ms as f64 / 1000.0,
        s.peak_rss_bytes
            .map(render::bytes)
            .unwrap_or_else(|| "?".into()),
        s.cpu_ms.unwrap_or(0) as f64 / 1000.0,
        if report.stopped_early { " (stopped early)" } else { "" }
    );
}

// -------------------------------------------------------------------------------------------
// `classify`

// One argument per flag of `kudu classify`.
#[allow(clippy::too_many_arguments)]
pub fn cmd_classify(
    cli: &Cli,
    day: Option<String>,
    from: Option<String>,
    to: Option<String>,
    no_model: bool,
    confirm: bool,
    auto: bool,
    json: bool,
) -> CliResult<()> {
    if auto {
        return cmd_classify_auto(cli);
    }
    let mut a = access(cli)?;
    let tz = zone_of(&a)?;
    let days = dates(
        tz.as_ref(),
        day.as_deref(),
        from.as_deref(),
        to.as_deref(),
        None,
    )?;
    let range = |d: &Date| zone::day_range(tz.as_ref(), *d);
    let mut classified = Vec::new();
    for d in &days {
        let (f, t) = range(d);
        classified.extend(classify_range(cli, &mut a, f, t)?);
    }
    let mut fresh = HashSet::new();
    if !no_model {
        let opts = JobOptions {
            trigger: Trigger::Manual,
            download: true,
            stop_when_active: false,
        };
        match run_model(cli, &mut a, &classified, &opts, &mut |m| eprintln!("{m}"))? {
            Ok((report, f)) => {
                print_job(&report);
                fresh = f;
                classified.clear();
                for d in &days {
                    let (f, t) = range(d);
                    classified.extend(classify_range(cli, &mut a, f, t)?);
                }
            }
            Err(why) => eprintln!("model: {why}"),
        }
    }
    let st = state(cli, &mut a)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&classified)?);
    } else {
        print_classified(&classified, &st.contexts, tz.as_ref(), &fresh);
    }
    if confirm {
        let mut n = 0;
        for c in &classified {
            let from_model = matches!(c.context_source, Source::Cache)
                || matches!(c.activity_source, Source::Cache);
            let Some(title) = c.stretch.item.title.clone().filter(|_| from_model) else {
                continue;
            };
            let context = (c.context_source == Source::Cache)
                .then(|| {
                    c.context
                        .and_then(|id| st.contexts.iter().find(|x| x.id == id))
                })
                .flatten()
                .map(|x| x.name.clone());
            let activity = (c.activity_source == Source::Cache)
                .then_some(c.activity)
                .flatten();
            if context.is_none() && activity.is_none() {
                continue;
            }
            ctx(
                cli,
                &mut a,
                ContextsRequest::AddRule {
                    kind: RuleKind::Title,
                    pattern: title,
                    context,
                    activity,
                    source: RuleSource::Answer,
                },
            )?;
            n += 1;
        }
        println!("confirmed {n} of the model's answers as rules");
    }
    Ok(())
}

fn print_classified(
    classified: &[Classified],
    contexts: &[Context],
    tz: &dyn TimeZone,
    fresh: &HashSet<String>,
) {
    let registry = Registry::builtin();
    let src = |s: Source, key: &str| match s {
        Source::Cache if fresh.contains(key) => "model",
        other => other.as_str(),
    };
    let mut total = 0;
    let mut by_ctx: std::collections::BTreeMap<String, Ms> = Default::default();
    let mut by_act: std::collections::BTreeMap<String, Ms> = Default::default();
    let mut by_src: std::collections::BTreeMap<&str, Ms> = Default::default();
    for c in classified {
        let s = &c.stretch;
        let key = s.item.key();
        let what = s
            .item
            .title
            .clone()
            .or_else(|| s.item.doc.clone())
            .unwrap_or_default();
        println!(
            "{}–{} {:>6}  {:<18} {:<8} {:<14} {:<10} {} — {}",
            render::clock(local(tz, s.start).ms_of_day),
            render::clock(local(tz, s.end).ms_of_day),
            render::duration_ms(s.active_ms),
            context_name(contexts, c.context),
            src(c.context_source, &key),
            c.activity.map(Activity::as_str).unwrap_or("?"),
            src(c.activity_source, &key),
            kudu_core::contexts::classify::app_label(&s.item.app, registry),
            what
        );
        total += s.active_ms;
        *by_ctx.entry(context_name(contexts, c.context)).or_default() += s.active_ms;
        *by_act
            .entry(
                c.activity
                    .map(|a| a.as_str().to_string())
                    .unwrap_or_else(|| "?".into()),
            )
            .or_default() += s.active_ms;
        *by_src.entry(src(c.context_source, &key)).or_default() += s.active_ms;
    }
    println!("\n{} stretches, {} active", classified.len(), hm(total));
    for (k, v) in &by_ctx {
        println!("  context {k:<20} {:>6}  {}", hm(*v), pct(*v, total));
    }
    for (k, v) in &by_act {
        println!("  activity {k:<19} {:>6}  {}", hm(*v), pct(*v, total));
    }
    let placed: Vec<String> = by_src
        .iter()
        .map(|(k, v)| format!("{k} {}", pct(*v, total)))
        .collect();
    println!("  contexts from: {}", placed.join(", "));
}

/// The daemon's automatic job: only through the daemon, only on mains power, never a download,
/// stopped when the person comes back. Silent: it prints nothing anyone reads.
fn cmd_classify_auto(cli: &Cli) -> CliResult<()> {
    let Some(c) = daemon_client(cli)? else {
        return Ok(());
    };
    if power::may_run(Trigger::Auto, power::current(), power::BATTERY_MIN_PERCENT).is_err() {
        return Ok(());
    }
    let mut a = Access::Daemon(c);
    let today = local(&LocalZone, now_ms()).date;
    let mut classified = Vec::new();
    for d in [Date::from_days(today.days() - 1), today] {
        let (f, t) = zone::day_range(&LocalZone, d);
        classified.extend(classify_range(cli, &mut a, f, t)?);
    }
    let opts = JobOptions {
        trigger: Trigger::Auto,
        download: false,
        stop_when_active: true,
    };
    let _ = run_model(cli, &mut a, &classified, &opts, &mut |_| {})?;
    Ok(())
}

// -------------------------------------------------------------------------------------------
// `contexts`

fn suggestions(
    cli: &Cli,
    a: &mut Access,
    days: i64,
) -> CliResult<(Vec<Suggestion>, ContextsState)> {
    let st = state(cli, a)?;
    let tz = zone_of(a)?;
    let today = local(tz.as_ref(), now_ms()).date;
    let from = local_midnight(tz.as_ref(), Date::from_days(today.days() - (days - 1)));
    let to = local_midnight(tz.as_ref(), today.succ());
    let classified = classify_range(cli, a, from, to)?;
    let mut hidden = st.rejected.clone();
    hidden.extend(st.contexts.iter().filter_map(|c| c.anchor.clone()));
    let s = suggest::suggest(&SuggestInput {
        classified: &classified,
        repos: &FsRepos::new(),
        registry: Registry::builtin(),
        hidden: &hidden,
        tz: tz.as_ref(),
    });
    Ok((s, st))
}

fn anchor_label(a: &Anchor) -> (&'static str, String) {
    match a {
        Anchor::Repo(v) => ("repo", v.clone()),
        Anchor::Folder(v) => ("folder", v.clone()),
        Anchor::File(v) => ("file", v.clone()),
        Anchor::Page(v) => ("page", v.clone()),
        Anchor::Domain(v) => ("site", v.clone()),
        Anchor::App(v) => ("app", v.clone()),
    }
}

pub fn cmd_suggest(cli: &Cli, days: i64, json: bool) -> CliResult<()> {
    let mut a = access(cli)?;
    let (list, st) = suggestions(cli, &mut a, days)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    if list.is_empty() {
        println!(
            "no new contexts to suggest from the last {days} days ({} confirmed)",
            st.contexts.len()
        );
        return Ok(());
    }
    println!("Suggested contexts, from the last {days} days (most time first):\n");
    for s in &list {
        println!(
            "[{}] {}  {}{}",
            s.id,
            s.name,
            hm(s.total_ms),
            s.mode
                .map(|m| format!("  (a {}?)", m.label()))
                .unwrap_or_default()
        );
        for e in s.evidence.iter().take(6) {
            let (kind, value) = anchor_label(&e.anchor);
            let label = if e.label != value && !value.ends_with(&e.label) {
                format!("  \"{}\"", e.label)
            } else {
                String::new()
            };
            println!("    {kind:<6} {value}{label}  {}", hm(e.ms));
        }
        if s.evidence.len() > 6 {
            println!("    … and {} more", s.evidence.len() - 6);
        }
        if let Some(k) = s.rules.iter().find(|r| r.kind == RuleKind::TitleKeyword) {
            println!("    titles with \"{}\"", k.pattern);
        }
        println!();
    }
    // An id is found again in the same window of days it was suggested from.
    let window = if days == SUGGEST_DAYS {
        String::new()
    } else {
        format!(" --days {days}")
    };
    println!(
        "Confirm one with `{BIN} contexts confirm ID{window} [--name NAME] [--mode job|side_project|course|client]`,"
    );
    println!("add it to a context with `--into NAME`, or `{BIN} contexts reject ID{window}`.");
    Ok(())
}

pub fn cmd_confirm(
    cli: &Cli,
    id: &str,
    days: i64,
    name: Option<String>,
    mode: Option<String>,
    into: Option<String>,
) -> CliResult<()> {
    let mut a = access(cli)?;
    let (list, _) = suggestions(cli, &mut a, days)?;
    let s = list.into_iter().find(|s| s.id == id).ok_or_else(|| {
        format!("no suggestion {id} in the last {days} days (see `{BIN} contexts suggest`)")
    })?;
    let mode = match mode.as_deref() {
        Some("none") => None,
        Some(m) => Some(Mode::parse(m).ok_or_else(|| format!("unknown mode {m:?}"))?),
        None => s.mode,
    };
    let name = name.unwrap_or_else(|| s.name.clone());
    ctx(
        cli,
        &mut a,
        ContextsRequest::Confirm {
            name: name.clone(),
            mode,
            anchor: Some(s.anchor.clone()),
            rules: s
                .rules
                .iter()
                .map(|r| NewRule {
                    kind: r.kind,
                    pattern: r.pattern.clone(),
                })
                .collect(),
            into: into.clone(),
        },
    )?;
    match into {
        Some(target) => println!("added {} rules to {target}", s.rules.len()),
        None => println!(
            "confirmed {name}{} with {} rules",
            mode.map(|m| format!(" ({})", m.label()))
                .unwrap_or_default(),
            s.rules.len()
        ),
    }
    Ok(())
}

pub fn cmd_reject(cli: &Cli, what: &str, days: i64) -> CliResult<()> {
    let mut a = access(cli)?;
    let st = state(cli, &mut a)?;
    if st.contexts.iter().any(|c| c.name == what) {
        let v = ctx(cli, &mut a, ContextsRequest::Remove { name: what.into() })?;
        println!(
            "removed the context {what}, its {} rules and {} labels",
            v["rules"], v["labels"]
        );
        return Ok(());
    }
    let (list, _) = suggestions(cli, &mut a, days)?;
    let s = list
        .into_iter()
        .find(|s| s.id == what)
        .ok_or_else(|| format!("no suggestion or context {what:?} in the last {days} days"))?;
    ctx(cli, &mut a, ContextsRequest::Reject { anchor: s.anchor })?;
    println!(
        "rejected {} ({}); it won't be suggested again",
        s.name, s.id
    );
    Ok(())
}

pub fn cmd_rename(cli: &Cli, from: &str, to: &str) -> CliResult<()> {
    let mut a = access(cli)?;
    ctx(
        cli,
        &mut a,
        ContextsRequest::Rename {
            from: from.into(),
            to: to.into(),
        },
    )?;
    println!("renamed {from} to {to}");
    Ok(())
}

pub fn cmd_mode(cli: &Cli, name: &str, mode: &str) -> CliResult<()> {
    let mut a = access(cli)?;
    let mode = match mode {
        "none" => None,
        m => Some(Mode::parse(m).ok_or_else(|| format!("unknown mode {m:?}"))?),
    };
    ctx(
        cli,
        &mut a,
        ContextsRequest::SetMode {
            name: name.into(),
            mode,
        },
    )?;
    println!("{name}: {}", mode.map(Mode::label).unwrap_or("no mode"));
    Ok(())
}

pub fn cmd_merge(cli: &Cli, from: &str, into: &str) -> CliResult<()> {
    let mut a = access(cli)?;
    ctx(
        cli,
        &mut a,
        ContextsRequest::Merge {
            from: from.into(),
            into: into.into(),
        },
    )?;
    println!("merged {from} into {into}");
    Ok(())
}

pub fn cmd_list(cli: &Cli) -> CliResult<()> {
    let mut a = access(cli)?;
    let st = state(cli, &mut a)?;
    if st.contexts.is_empty() {
        println!("no contexts yet: `{BIN} contexts suggest`");
        return Ok(());
    }
    let tz = zone_of(&a)?;
    let (from, to) = zone::week_range(None, tz.as_ref())?;
    let classified = classify_range(cli, &mut a, from, to)?;
    for c in &st.contexts {
        let ms: Ms = classified
            .iter()
            .filter(|x| x.context == Some(c.id))
            .map(|x| x.stretch.active_ms)
            .sum();
        let rules = st.rules.iter().filter(|r| r.context == Some(c.id)).count();
        println!(
            "{:<24} {:<13} {:>3} rules  {} this week",
            c.name,
            c.mode.map(Mode::label).unwrap_or("-"),
            rules,
            hm(ms)
        );
    }
    Ok(())
}

pub fn cmd_rules(cli: &Cli, json: bool) -> CliResult<()> {
    let mut a = access(cli)?;
    let st = state(cli, &mut a)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&st.rules)?);
        return Ok(());
    }
    for r in &st.rules {
        println!(
            "{:>4}  {:<13} {:<40} {:<20} {:<13} {}",
            r.id,
            r.kind.as_str(),
            r.pattern,
            context_name(&st.contexts, r.context),
            r.activity.map(Activity::as_str).unwrap_or("-"),
            r.source.as_str()
        );
    }
    println!(
        "{} rules. `{BIN} contexts rules add --kind KIND --pattern P [--context NAME] [--activity A]`, `{BIN} contexts rules remove ID`",
        st.rules.len()
    );
    Ok(())
}

pub fn cmd_rule_add(
    cli: &Cli,
    kind: &str,
    pattern: &str,
    context: Option<String>,
    activity: Option<String>,
) -> CliResult<()> {
    let kind = RuleKind::parse(kind).ok_or_else(|| {
        format!(
            "unknown kind {kind:?}: one of {}",
            RuleKind::ALL.map(RuleKind::as_str).join(", ")
        )
    })?;
    let activity = match activity {
        Some(a) => Some(Activity::parse(&a).ok_or_else(|| format!("unknown activity type {a:?}"))?),
        None => None,
    };
    let mut a = access(cli)?;
    let v = ctx(
        cli,
        &mut a,
        ContextsRequest::AddRule {
            kind,
            pattern: pattern.into(),
            context,
            activity,
            source: RuleSource::User,
        },
    )?;
    println!("rule {}", v["rule"]);
    Ok(())
}

pub fn cmd_rule_remove(cli: &Cli, id: i64) -> CliResult<()> {
    let mut a = access(cli)?;
    let v = ctx(cli, &mut a, ContextsRequest::RemoveRule { id })?;
    if v["removed"].as_bool() == Some(true) {
        println!("removed rule {id}");
        Ok(())
    } else {
        Err(format!("there is no rule {id}").into())
    }
}

// -------------------------------------------------------------------------------------------
// `label`

pub fn cmd_label(cli: &Cli, day: Option<String>, no_model: bool) -> CliResult<()> {
    let mut a = access(cli)?;
    let tz = zone_of(&a)?;
    let date = dates(tz.as_ref(), day.as_deref(), None, None, None)?[0];
    let (from, to) = zone::day_range(tz.as_ref(), date);
    let mut classified = classify_range(cli, &mut a, from, to)?;
    if !no_model {
        let opts = JobOptions {
            trigger: Trigger::Manual,
            download: true,
            stop_when_active: false,
        };
        match run_model(cli, &mut a, &classified, &opts, &mut |m| eprintln!("{m}"))? {
            Ok((report, _)) => {
                print_job(&report);
                classified = classify_range(cli, &mut a, from, to)?;
            }
            Err(why) => eprintln!("model: {why}"),
        }
    }
    let st = state(cli, &mut a)?;
    let existing: Vec<Label> = serde_json::from_value(ctx(
        cli,
        &mut a,
        ContextsRequest::Labels {
            from_ms: from,
            to_ms: to,
            host: cli.host.clone(),
        },
    )?)?;
    let rows = label::rows(&classified, &existing, Registry::builtin());
    if rows.is_empty() {
        println!("nothing to label on {date}");
        return Ok(());
    }
    let mut session = Session::new(rows, st.contexts.clone(), date.to_string(), tz);
    let started = std::time::Instant::now();
    let host = cli.host.clone();
    let mut apply = |e: &Effect| -> Result<Option<Context>, String> {
        match e {
            Effect::Save(l) => ctx(
                cli,
                &mut a,
                ContextsRequest::PutLabels {
                    host: host.clone(),
                    labels: vec![l.clone()],
                },
            )
            .map(|_| None)
            .map_err(|e| e.to_string()),
            Effect::NewContext(name) => {
                ctx(
                    cli,
                    &mut a,
                    ContextsRequest::Confirm {
                        name: name.clone(),
                        mode: None,
                        anchor: None,
                        rules: vec![],
                        into: None,
                    },
                )
                .map_err(|e| e.to_string())?;
                let st = state(cli, &mut a).map_err(|e| e.to_string())?;
                Ok(st.contexts.into_iter().find(|c| &c.name == name))
            }
            Effect::Quit => Ok(None),
        }
    };
    label_tui::run(&mut session, &mut apply)?;
    let (done, total, keys) = session.stats();
    println!(
        "labelled {done} of {total} stretches on {date} in {} min, {keys} keys",
        started.elapsed().as_secs() / 60
    );
    Ok(())
}

// -------------------------------------------------------------------------------------------
// `eval`

pub fn cmd_eval(
    cli: &Cli,
    days: Option<String>,
    from: Option<String>,
    to: Option<String>,
    persona_name: Option<String>,
    with_model: bool,
    json: bool,
) -> CliResult<()> {
    if let Some(p) = persona_name {
        return eval_persona(&p, with_model, json);
    }
    let mut a = access(cli)?;
    let tz = zone_of(&a)?;
    let list = dates(
        tz.as_ref(),
        None,
        from.as_deref(),
        to.as_deref(),
        days.as_deref(),
    )?;
    let mut classified = Vec::new();
    let mut labels: Vec<Label> = Vec::new();
    for d in &list {
        let (f, t) = zone::day_range(tz.as_ref(), *d);
        classified.extend(classify_range(cli, &mut a, f, t)?);
        labels.extend(serde_json::from_value::<Vec<Label>>(ctx(
            cli,
            &mut a,
            ContextsRequest::Labels {
                from_ms: f,
                to_ms: t,
                host: cli.host.clone(),
            },
        )?)?);
    }
    if labels.is_empty() {
        return Err(
            format!("no labels on those days: label them first (`{BIN} label --day …`)").into(),
        );
    }
    let mut fresh = HashSet::new();
    if with_model {
        let opts = JobOptions {
            trigger: Trigger::Manual,
            download: true,
            stop_when_active: false,
        };
        match run_model(cli, &mut a, &classified, &opts, &mut |m| eprintln!("{m}"))? {
            Ok((report, f)) => {
                print_job(&report);
                fresh = f;
                classified.clear();
                for d in &list {
                    let (f, t) = zone::day_range(tz.as_ref(), *d);
                    classified.extend(classify_range(cli, &mut a, f, t)?);
                }
            }
            Err(why) => eprintln!("model: {why}"),
        }
    }
    let st = state(cli, &mut a)?;
    labels.sort_by_key(|l| l.start);
    let truth: Vec<Truth> = labels
        .iter()
        .map(|l| Truth {
            start: l.start,
            end: l.end,
            context: l.context.map(|id| context_name(&st.contexts, Some(id))),
            activity: l.activity,
        })
        .collect();
    let report = eval::evaluate(&classified, &st.contexts, &truth, &fresh);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "days: {}",
            list.iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        print!("{report}");
    }
    Ok(())
}

fn eval_persona(name: &str, with_model: bool, json: bool) -> CliResult<()> {
    let p = parse_persona(name)?;
    let dir = std::env::temp_dir().join(format!("persona-eval-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let result = (|| -> CliResult<()> {
        let mut run = persona::record(p, &dir.join("persona.db"))?;
        let start = || -> Result<Sidecar, String> {
            let bin = model::sidecar_path().ok_or("no model sidecar")?;
            let file = model::model_path(&MODEL).ok_or("no model file")?;
            if std::env::var_os(kudu_brand::ENV_MODEL).is_none() {
                model::verify(&file, &MODEL)?;
            }
            Sidecar::start(model::sidecar_command(&bin, &file))
        };
        let out = persona::evaluate(&mut run, if with_model { Some(&start) } else { None })?;
        if json {
            println!("{}", serde_json::to_string_pretty(&out.report)?);
            return Ok(());
        }
        println!("persona {}: {} suggestions", p.slug(), out.decisions.len());
        for (s, d) in &out.decisions {
            println!("  {:?}: {} [{}] {}", d, s.name, s.id, hm(s.total_ms));
        }
        if let Some(j) = &out.job {
            print_job(j);
        }
        print!("{}", out.report);
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

// -------------------------------------------------------------------------------------------
// `model`

pub fn cmd_model(cli: &Cli, action: Option<&str>) -> CliResult<()> {
    match action.unwrap_or("status") {
        "status" => {
            println!(
                "model: {} ({}, {} MB)",
                MODEL.name,
                MODEL.licence,
                MODEL.size / 1_000_000
            );
            println!("  from {}", MODEL.url);
            println!("  SHA-256 {}", MODEL.sha256);
            match model::model_path(&MODEL) {
                Some(p) if p.exists() => println!("  file: {} (present)", p.display()),
                Some(p) => println!(
                    "  file: {} (not downloaded: `{BIN} model download`)",
                    p.display()
                ),
                None => println!("  file: no folder for it"),
            }
            match model::sidecar_path() {
                Some(p) => println!("  sidecar: {}", p.display()),
                None => println!("  sidecar: not installed beside this binary: rules only"),
            }
            println!(
                "  power now: {:?}; the model never runs on battery under {}%",
                power::current(),
                power::BATTERY_MIN_PERCENT
            );
            if let Ok(mut a) = access(cli) {
                if let Ok(st) = state(cli, &mut a) {
                    println!(
                        "  {}; {} cached answers",
                        if st.model_enabled { "on" } else { "off" },
                        st.answers
                    );
                    if let Some(j) = st.last_job {
                        println!("  last job: {j}");
                    }
                }
            }
            Ok(())
        }
        "download" => {
            let dir = model::models_dir().ok_or("no folder for the model")?;
            let p = model::ensure_model(&MODEL, &dir, &model::Curl, &mut |m| eprintln!("{m}"))?;
            println!("{} is ready", p.display());
            Ok(())
        }
        "remove" => {
            let dir = model::models_dir().ok_or("no folder for the model")?;
            for f in [MODEL.file.to_string(), format!("{}.verified", MODEL.file)] {
                let _ = std::fs::remove_file(dir.join(f));
            }
            println!("removed the model; rules still work (`{BIN} model download` brings it back)");
            Ok(())
        }
        "on" | "off" => {
            let mut a = access(cli)?;
            ctx(
                cli,
                &mut a,
                ContextsRequest::Model {
                    enabled: Some(action == Some("on")),
                },
            )?;
            println!("the model is {}", action.unwrap_or_default());
            Ok(())
        }
        "reset" => {
            let mut a = access(cli)?;
            let v = ctx(cli, &mut a, ContextsRequest::ClearAnswers)?;
            println!("forgot {} cached answers", v["cleared"]);
            Ok(())
        }
        other => Err(format!(
            "unknown model action {other:?}: status, download, remove, on, off, reset"
        )
        .into()),
    }
}

// -------------------------------------------------------------------------------------------
// The dry run on real days: what would be proposed and placed, in counts only.

/// Reads days through any daemon (an older one too: only `timeline`), and works out in memory
/// what I5 would propose and place, writing nothing. Prints counts and shares only, never a
/// title, path or address.
pub fn cmd_dry_run(cli: &Cli, from: &str, to: &str, with_model: bool) -> CliResult<()> {
    let Some(mut c) = daemon_client(cli)? else {
        return Err("the dry run reads a running daemon's days".into());
    };
    let tz = LocalZone;
    let list = dates(&tz, None, Some(from), Some(to), None)?;
    let mut segs = Vec::new();
    let mut per_day = Vec::new();
    for d in &list {
        let (f, t) = zone::day_range(&tz, *d);
        let day: Vec<Segment> = serde_json::from_value(call(
            &mut c,
            Request::Timeline {
                from_ms: f,
                to_ms: t,
                host: cli.host.clone(),
            },
        )?)?;
        per_day.push((d.to_string(), contexts::stretches(&day).len()));
        segs.extend(day);
    }
    let registry = Registry::builtin();
    let repos = FsRepos::new();
    let answers = Default::default();
    let classify = |rules: &[Rule], have: bool, answers: &kudu_core::contexts::Answers| {
        contexts::classify(
            contexts::stretches(&segs),
            &ClassifyInput {
                rules,
                answers,
                repos: &repos,
                registry,
                have_contexts: have,
            },
        )
    };
    let before = classify(&[], false, &answers);
    let total_before: Ms = before.iter().map(|c| c.stretch.active_ms).sum();
    let suggestions = suggest::suggest(&SuggestInput {
        classified: &before,
        repos: &repos,
        registry,
        hidden: &[],
        tz: &tz,
    });
    // Every proposal confirmed as it is: the most the rules could cover.
    let contexts_all: Vec<Context> = suggestions
        .iter()
        .enumerate()
        .map(|(i, s)| Context {
            id: i as i64 + 1,
            name: format!("context {}", i + 1),
            mode: s.mode,
            anchor: Some(s.anchor.clone()),
        })
        .collect();
    let mut rules = Vec::new();
    for (i, s) in suggestions.iter().enumerate() {
        for r in &s.rules {
            rules.push(Rule {
                id: rules.len() as i64 + 1,
                kind: r.kind,
                pattern: r.pattern.clone(),
                context: Some(i as i64 + 1),
                activity: None,
                source: RuleSource::Suggested,
            });
        }
    }
    let after = classify(&rules, !contexts_all.is_empty(), &answers);
    let total: Ms = after.iter().map(|c| c.stretch.active_ms).sum();
    let share = |f: &dyn Fn(&Classified) -> bool| -> String {
        pct(
            after
                .iter()
                .filter(|c| f(c))
                .map(|c| c.stretch.active_ms)
                .sum(),
            total,
        )
    };
    println!(
        "days: {}",
        list.iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("active time (not excluded): {}", hm(total));
    for (d, n) in &per_day {
        println!("  {d}: {n} stretches to label");
    }
    {
        // Anchors by kind: how many, how much time, how many over the seed minimum.
        let mut kinds: std::collections::BTreeMap<&str, (usize, Ms, usize)> = Default::default();
        let mut per: std::collections::BTreeMap<Anchor, Ms> = Default::default();
        for c in &before {
            *per.entry(suggest::anchor_of(&c.stretch.item, &repos))
                .or_default() += c.stretch.active_ms;
        }
        for (a, ms) in &per {
            let e = kinds.entry(anchor_label(a).0).or_default();
            e.0 += 1;
            e.1 += ms;
            if *ms >= suggest::SEED_MIN_MS {
                e.2 += 1;
            }
        }
        for (k, (n, ms, big)) in kinds {
            println!(
                "  anchors {k:<6} {n:>3}, {} of the time, {big} over 15 min",
                pct(ms, total_before)
            );
        }
    }
    println!("suggested contexts: {}", suggestions.len());
    for (i, s) in suggestions.iter().enumerate() {
        println!(
            "  context {}: {} of the time, {} pieces of evidence, {} rules, mode {}",
            i + 1,
            pct(s.total_ms, total),
            s.evidence.len(),
            s.rules.len(),
            s.mode.map(Mode::label).unwrap_or("?")
        );
    }
    println!("if every suggestion were confirmed as it is:");
    println!(
        "  contexts by rules        {}",
        share(&|c| c.context_source == Source::Rule)
    );
    println!(
        "  contexts by neighbours   {}",
        share(&|c| c.context_source == Source::Neighbours)
    );
    println!(
        "  contexts by the sitting  {}",
        share(&|c| c.context_source == Source::Sitting)
    );
    {
        // Sittings: how much open time sits in a sitting with nothing placed at all.
        let mut sittings: std::collections::BTreeMap<usize, (Ms, bool)> = Default::default();
        for c in &after {
            let e = sittings.entry(c.stretch.sitting).or_default();
            e.0 += c.stretch.active_ms;
            e.1 |= c.context_source == Source::Rule;
        }
        let bare: Ms = sittings
            .values()
            .filter(|(_, placed)| !placed)
            .map(|(ms, _)| ms)
            .sum();
        println!(
            "  sittings: {}, {} of the time in sittings with no stretch placed by a rule",
            sittings.len(),
            pct(bare, total)
        );
    }
    println!("  left for the model       {}", share(&|c| c.ask_context));
    println!(
        "  left open (generic)      {}",
        share(&|c| c.context_source == Source::None && !c.ask_context)
    );
    println!(
        "  activity types by rules or the tables {} (sure {})",
        share(&|c| matches!(c.activity_source, Source::Rule | Source::Builtin)),
        share(&|c| c.activity_source == Source::Builtin && !c.ask_activity)
    );
    println!(
        "  activity types left for the model     {}",
        share(&|c| c.ask_activity)
    );
    let queries = job::queries(&after, &contexts_all);
    println!("  distinct items for the model: {}", queries.len());
    if with_model && !queries.is_empty() {
        power::may_run(
            Trigger::Manual,
            power::current(),
            power::BATTERY_MIN_PERCENT,
        )?;
        let bin = model::sidecar_path().ok_or("no model sidecar")?;
        let file = model::model_path(&MODEL).ok_or("no model file")?;
        let (got, report) = job::ask(
            Sidecar::start(model::sidecar_command(&bin, &file))?,
            &queries,
            &contexts_all,
            &rules,
            registry,
            &mut || true,
        )?;
        print_job(&report);
        let answers: kudu_core::contexts::Answers = got
            .into_iter()
            .collect::<std::collections::HashMap<String, Answer>>();
        let with = contexts::classify(
            contexts::stretches(&segs),
            &ClassifyInput {
                rules: &rules,
                answers: &answers,
                repos: &repos,
                registry,
                have_contexts: true,
            },
        );
        let share2 = |f: &dyn Fn(&Classified) -> bool| -> String {
            pct(
                with.iter()
                    .filter(|c| f(c))
                    .map(|c| c.stretch.active_ms)
                    .sum(),
                total,
            )
        };
        println!(
            "  with the model: contexts by the model {} (of which none {}), still open {}",
            share2(&|c| c.context_source == Source::Cache),
            share2(&|c| c.context_source == Source::Cache && c.context.is_none()),
            share2(&|c| c.context_source == Source::None)
        );
        println!(
            "                  activity types by the model {}, still open {}",
            share2(&|c| c.activity_source == Source::Cache),
            share2(&|c| c.activity_source == Source::None)
        );
    }
    Ok(())
}
