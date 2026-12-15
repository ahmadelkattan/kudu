//! The one binary for everything (its name is `kudu_brand::BIN`). Its `daemon` command is the
//! always-on recorder; every other command is the CLI. While a daemon owns the store, the CLI talks to it through its local
//! socket and never opens the store itself; with no daemon running it opens the store directly.
//! The fixture commands (`ingest`, `fixture`, `key`) are for development; see the README.

mod compare;
mod contexts_cmd;
mod label_tui;
mod render;
mod zone;

use clap::{Parser, Subcommand};
use kudu_brand::{ACTIVE, BIN};
use kudu_core::key::{DevFileKeyProvider, KeyProvider, KeychainKeyProvider};
use kudu_core::metrics::{self, Metrics, MetricsConfig};
use kudu_core::recorder::{self, Recorder};
use kudu_core::segments::Segment;
use kudu_core::store::Store;
use kudu_core::time::{
    local, local_midnight, Date, FixedOffset, TimeZone, WorkingHours, HOUR_MS, MINUTE_MS,
};
use kudu_core::Ms;
use kudu_daemon::lock::{self, StoreLock};
use kudu_daemon::paths::{self, Paths};
use kudu_daemon::proto::SettingsReport;
use kudu_daemon::proto::{Request, Response, StatusReport};
use kudu_fixtures::{week, PersonaId, Settings, Week, DEFAULT_SEED};
use std::error::Error;
use std::path::PathBuf;
use zone::{now_ms, LocalZone};

type CliResult<T> = Result<T, Box<dyn Error>>;

const SETTING_UTC_OFFSET_MIN: &str = "utc_offset_min";
const SETTING_METRICS_CONFIG: &str = kudu_daemon::service::SETTING_METRICS_CONFIG;

#[derive(Parser)]
#[command(
    name = BIN,
    version,
    about = "A local, private record of how you work. The `daemon` command records; the rest read and manage what it records."
)]
struct Cli {
    /// Path to the encrypted database. Default: the OS data directory.
    #[arg(long, env = kudu_brand::ENV_DB, global = true)]
    db: Option<PathBuf>,
    /// A plain-hex key file to use instead of the OS key store. Development only.
    #[arg(long, env = kudu_brand::ENV_DEV_KEY_FILE, global = true)]
    dev_key_file: Option<PathBuf>,
    /// The OS key store account that holds this store's key.
    #[arg(long, global = true, default_value = "default", hide = true)]
    keychain_account: String,
    /// The host to report on. Default: the daemon's own, or the most recently active one.
    #[arg(long, global = true)]
    host: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the recorder (the login item runs this). Stops cleanly on SIGTERM or Ctrl-C.
    Daemon {
        /// Also observe the test-only lock notifications (end-to-end tests).
        #[arg(long, hide = true)]
        test_notifications: bool,
        /// Flush interval in milliseconds (default 5000).
        #[arg(long, hide = true, default_value_t = 5000)]
        flush_every_ms: i64,
        /// Windows: run the daemon as a child with no window, and start it again if it dies
        /// (the login item runs this).
        #[arg(long, hide = true)]
        supervise: bool,
        /// Tests only: treat this app as the one in front for the browser extension's tab.
        #[arg(long, hide = true)]
        test_frontmost: Option<String>,
    },
    /// Install the daemon as a login item (a LaunchAgent on macOS, a Run entry on Windows) and
    /// start it.
    Install {
        #[arg(long, hide = true, default_value = ACTIVE.launchd_label())]
        label: String,
        /// Allow installing a binary that isn't inside the app bundle (tests).
        #[arg(long, hide = true)]
        allow_unbundled: bool,
        /// Where launchd writes the daemon's log. Default: daemon.log in the app's folder in
        /// ~/Library/Logs.
        #[arg(long, hide = true)]
        log: Option<PathBuf>,
        /// Pass --test-notifications to the daemon (tests).
        #[arg(long, hide = true)]
        test_notifications: bool,
    },
    /// Read the store's key as the daemon does, with no dialog allowed. `install` runs it to
    /// check that the daemon will be able to read the key it just approved.
    #[command(hide = true)]
    CheckKey,
    /// Stop the daemon and remove the login item. Your data stays (`wipe` removes it).
    Uninstall {
        #[arg(long, hide = true, default_value = ACTIVE.launchd_label())]
        label: String,
    },
    /// Show events live, as the daemon records them (after the privacy rules).
    Probe {
        /// Also show heartbeats that only extended an event.
        #[arg(long)]
        all: bool,
        /// One JSON object per line.
        #[arg(long)]
        json: bool,
        /// Stop after this many seconds.
        #[arg(long)]
        seconds: Option<u64>,
    },
    /// Feed a synthetic persona week's signals into the store.
    Ingest {
        #[arg(long)]
        persona: String,
        #[arg(long)]
        seed: Option<u64>,
    },
    /// Write a persona week's signals as JSON Lines, without touching the store.
    Fixture {
        #[arg(long)]
        persona: String,
        #[arg(long)]
        seed: Option<u64>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Compute metrics for a persona week already ingested and compare against its answer key.
    Key {
        #[arg(long)]
        persona: String,
        #[arg(long)]
        seed: Option<u64>,
    },
    /// Print every metric for a range.
    Metrics {
        /// One local day: YYYY-MM-DD, `today`, or `last` (the last day with activity, a day
        /// ending at 05:00 the next morning).
        #[arg(long)]
        day: Option<String>,
        /// First local day, YYYY-MM-DD (with --to).
        #[arg(long)]
        from: Option<String>,
        /// Last local day, YYYY-MM-DD, included.
        #[arg(long)]
        to: Option<String>,
        /// The ingested fixture's week, or the current local week (the default).
        #[arg(long)]
        week: bool,
        #[arg(long)]
        json: bool,
    },
    /// Print one day's timeline, segment by segment.
    Timeline {
        /// YYYY-MM-DD, `today`, or `last` (as for `metrics`).
        #[arg(long)]
        day: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Today's time per known tool (AI chat, docs, mail, chat …), from the tool registry
    /// shipped in the binary. A page's domain counts before its browser.
    Tools {
        /// YYYY-MM-DD, `today`, or `last` (as for `metrics`).
        #[arg(long)]
        day: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Delete a range of events.
    Delete {
        /// The hour before now.
        #[arg(long)]
        last_hour: bool,
        /// Since local midnight.
        #[arg(long)]
        today: bool,
        /// Start, local: YYYY-MM-DD (midnight) or YYYY-MM-DDTHH:MM.
        #[arg(long)]
        from: Option<String>,
        /// End, local, same forms; the instant itself (a bare date means that day's midnight).
        #[arg(long)]
        to: Option<String>,
    },
    /// Export the store as one JSON document.
    Export {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Delete the database and its key. Refuses without `--yes`.
    Wipe {
        #[arg(long)]
        yes: bool,
    },
    /// Stop recording until `resume`, or for `--minutes`.
    Pause {
        #[arg(long)]
        minutes: Option<u64>,
    },
    /// Resume recording after a pause.
    Resume,
    /// Print the daemon's and the store's status.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Add an app or a domain to the user's exclusions.
    Exclude {
        #[arg(long)]
        app: Option<String>,
        #[arg(long)]
        domain: Option<String>,
    },
    /// Set or clear the retention period.
    Retention {
        #[arg(long)]
        days: Option<u32>,
        #[arg(long)]
        off: bool,
    },
    /// Delete everything older than the retention period, if one is set.
    Prune,
    /// Contexts (I5): the parts of your life your work belongs to, proposed from your own
    /// folders, repositories and sites, and confirmed by you. `contexts suggest` to start.
    Contexts {
        #[command(subcommand)]
        action: Option<ContextsAction>,
    },
    /// Each stretch of a day with its context and activity type, and where each came from.
    /// The local model is asked about what the rules can't place (on mains power, or on a
    /// battery above half); its answers are cached.
    Classify {
        /// YYYY-MM-DD or `today` (the default).
        #[arg(long)]
        day: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        /// Rules and cached answers only.
        #[arg(long)]
        no_model: bool,
        /// Keep the model's answers shown as rules.
        #[arg(long)]
        confirm: bool,
        /// The daemon's own job while you're away (through the daemon, mains power only).
        #[arg(long, hide = true)]
        auto: bool,
        #[arg(long)]
        json: bool,
    },
    /// Label a day, stretch by stretch: your answers are the answer key `eval` measures
    /// against. Kudu's guesses are filled in, so most answers are one key.
    Label {
        /// YYYY-MM-DD or `today` (the default).
        #[arg(long)]
        day: Option<String>,
        /// Don't run the model for the guesses.
        #[arg(long)]
        no_model: bool,
    },
    /// How often the contexts and activity types agree with your labels, by where each came
    /// from (rules, the cache, the model, the neighbours); or with a persona week's truth.
    Eval {
        /// Comma-separated days, YYYY-MM-DD.
        #[arg(long)]
        days: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        /// A persona week instead: multi-hat, freelancer or employee.
        #[arg(long)]
        persona: Option<String>,
        /// Run the model first for what it hasn't answered yet.
        #[arg(long)]
        model: bool,
        #[arg(long)]
        json: bool,
    },
    /// The local model: `status` (the default), `download`, `remove`, `on`, `off`, `reset`
    /// (forget its cached answers).
    Model { action: Option<String> },
    /// Print every name this build leaves on a machine: the app, the bundle id, the folders.
    Brand {
        /// `BRAND_<NAME>='value'` lines, for `eval "$(kudu brand --shell)"` in a script.
        #[arg(long)]
        shell: bool,
        /// One JSON object.
        #[arg(long)]
        json: bool,
        /// `extension/brand.js`, the names the browser extension needs.
        #[arg(long)]
        extension_js: bool,
    },
}

#[derive(Subcommand)]
enum ContextsAction {
    /// Your confirmed contexts, with this week's time.
    List,
    /// Proposed contexts, most time first, with their evidence.
    Suggest {
        /// How many days back to look.
        #[arg(long, default_value_t = contexts_cmd::SUGGEST_DAYS)]
        days: i64,
        #[arg(long)]
        json: bool,
    },
    /// Confirm a suggestion by its id: a context with its evidence as rules.
    Confirm {
        id: String,
        /// The days `suggest` looked at, if not the default.
        #[arg(long, default_value_t = contexts_cmd::SUGGEST_DAYS)]
        days: i64,
        #[arg(long)]
        name: Option<String>,
        /// job, side_project, course, client, or none.
        #[arg(long)]
        mode: Option<String>,
        /// Add its rules to this context instead.
        #[arg(long)]
        into: Option<String>,
    },
    Rename {
        from: String,
        to: String,
    },
    /// Set a context's mode: job, side_project, course, client, or none.
    Mode {
        name: String,
        mode: String,
    },
    /// Move one context's rules and labels into another, and remove the first.
    Merge {
        from: String,
        into: String,
    },
    /// Reject a suggestion (by id) so it isn't proposed again, or remove a context (by name).
    Reject {
        what: String,
        /// The days `suggest` looked at, if not the default.
        #[arg(long, default_value_t = contexts_cmd::SUGGEST_DAYS)]
        days: i64,
    },
    /// The rules: list them, or `add` and `remove` one.
    Rules {
        #[command(subcommand)]
        action: Option<RulesAction>,
        #[arg(long)]
        json: bool,
    },
    /// What I5 would propose and place on real days, in counts only, writing nothing.
    #[command(hide = true)]
    DryRun {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long)]
        model: bool,
    },
}

#[derive(Subcommand)]
enum RulesAction {
    Add {
        /// app, doc_prefix, url_prefix, repo, domain, title_keyword or title.
        #[arg(long)]
        kind: String,
        #[arg(long)]
        pattern: String,
        #[arg(long)]
        context: Option<String>,
        #[arg(long)]
        activity: Option<String>,
    },
    Remove {
        id: i64,
    },
}

fn main() {
    // Files this binary creates (the database and its WAL, exports) are readable by the user
    // only.
    kudu_daemon::run::private_umask();
    // A browser starting the native-messaging host passes the extension's origin first.
    if let Some(origin) = std::env::args().nth(1) {
        if kudu_daemon::native_host::is_extension_origin(&origin) {
            std::process::exit(native_host(&origin));
        }
    }
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// The native-messaging host: relays the extension's messages to the daemon of the default
/// store (or of the store `KUDU_DB` names, as the tests do).
fn native_host(origin: &str) -> i32 {
    let db = match std::env::var_os(kudu_brand::ENV_DB) {
        Some(p) => PathBuf::from(p),
        None => match paths::default_db() {
            Ok(p) => p,
            Err(_) => return 1,
        },
    };
    kudu_daemon::native_host::run(origin, &Paths::for_db(&db))
}

fn run() -> CliResult<()> {
    let cli = Cli::parse();
    match &cli.command {
        Command::Daemon {
            test_notifications,
            flush_every_ms,
            supervise,
            test_frontmost,
        } => cmd_daemon(
            &cli,
            *test_notifications,
            *flush_every_ms,
            *supervise,
            test_frontmost.clone(),
        ),
        Command::Install {
            label,
            allow_unbundled,
            log,
            test_notifications,
        } => cmd_install(
            &cli,
            label,
            *allow_unbundled,
            log.clone(),
            *test_notifications,
        ),
        Command::CheckKey => cmd_check_key(&cli),
        Command::Uninstall { label } => cmd_uninstall(&cli, label),
        Command::Probe { all, json, seconds } => cmd_probe(&cli, *all, *json, *seconds),
        Command::Ingest { persona, seed } => cmd_ingest(&cli, persona, *seed),
        Command::Fixture { persona, seed, out } => cmd_fixture(persona, *seed, out.clone()),
        Command::Key { persona, seed } => {
            if cmd_key(&cli, persona, *seed)? {
                Ok(())
            } else {
                std::process::exit(1);
            }
        }
        Command::Metrics {
            day,
            from,
            to,
            week,
            json,
        } => cmd_metrics(&cli, day.clone(), from.clone(), to.clone(), *week, *json),
        Command::Timeline { day, json } => cmd_timeline(&cli, day.clone(), *json),
        Command::Tools { day, json } => cmd_tools(&cli, day.clone(), *json),
        Command::Delete {
            last_hour,
            today,
            from,
            to,
        } => cmd_delete(&cli, *last_hour, *today, from.clone(), to.clone()),
        Command::Export { out } => cmd_export(&cli, out.clone()),
        Command::Wipe { yes } => cmd_wipe(&cli, *yes),
        Command::Pause { minutes } => cmd_pause(&cli, *minutes),
        Command::Resume => cmd_resume(&cli),
        Command::Status { json } => cmd_status(&cli, *json),
        Command::Exclude { app, domain } => cmd_exclude(&cli, app.clone(), domain.clone()),
        Command::Retention { days, off } => cmd_retention(&cli, *days, *off),
        Command::Prune => cmd_prune(&cli),
        Command::Brand {
            shell,
            json,
            extension_js,
        } => cmd_brand(*shell, *json, *extension_js),
        Command::Contexts { action } => match action {
            None | Some(ContextsAction::List) => contexts_cmd::cmd_list(&cli),
            Some(ContextsAction::Suggest { days, json }) => {
                contexts_cmd::cmd_suggest(&cli, (*days).max(1), *json)
            }
            Some(ContextsAction::Confirm {
                id,
                days,
                name,
                mode,
                into,
            }) => contexts_cmd::cmd_confirm(
                &cli,
                id,
                (*days).max(1),
                name.clone(),
                mode.clone(),
                into.clone(),
            ),
            Some(ContextsAction::Rename { from, to }) => contexts_cmd::cmd_rename(&cli, from, to),
            Some(ContextsAction::Mode { name, mode }) => contexts_cmd::cmd_mode(&cli, name, mode),
            Some(ContextsAction::Merge { from, into }) => contexts_cmd::cmd_merge(&cli, from, into),
            Some(ContextsAction::Reject { what, days }) => {
                contexts_cmd::cmd_reject(&cli, what, (*days).max(1))
            }
            Some(ContextsAction::Rules { action, json }) => match action {
                None => contexts_cmd::cmd_rules(&cli, *json),
                Some(RulesAction::Add {
                    kind,
                    pattern,
                    context,
                    activity,
                }) => contexts_cmd::cmd_rule_add(
                    &cli,
                    kind,
                    pattern,
                    context.clone(),
                    activity.clone(),
                ),
                Some(RulesAction::Remove { id }) => contexts_cmd::cmd_rule_remove(&cli, *id),
            },
            Some(ContextsAction::DryRun { from, to, model }) => {
                contexts_cmd::cmd_dry_run(&cli, from, to, *model)
            }
        },
        Command::Classify {
            day,
            from,
            to,
            no_model,
            confirm,
            auto,
            json,
        } => contexts_cmd::cmd_classify(
            &cli,
            day.clone(),
            from.clone(),
            to.clone(),
            *no_model,
            *confirm,
            *auto,
            *json,
        ),
        Command::Label { day, no_model } => contexts_cmd::cmd_label(&cli, day.clone(), *no_model),
        Command::Eval {
            days,
            from,
            to,
            persona,
            model,
            json,
        } => contexts_cmd::cmd_eval(
            &cli,
            days.clone(),
            from.clone(),
            to.clone(),
            persona.clone(),
            *model,
            *json,
        ),
        Command::Model { action } => contexts_cmd::cmd_model(&cli, action.as_deref()),
    }
}

// ---------------------------------------------------------------------------------------
// Shared setup: the database path, the key provider, the daemon or the store, the host and
// the time zone.

fn db_path(cli: &Cli) -> CliResult<PathBuf> {
    match &cli.db {
        Some(p) => Ok(p.clone()),
        None => Ok(paths::default_db()?),
    }
}

fn store_paths(cli: &Cli) -> CliResult<Paths> {
    Ok(Paths::for_db(&db_path(cli)?))
}

/// The key provider for this run. Prints the dev-key-file warning once, here.
fn key_provider(cli: &Cli) -> Box<dyn KeyProvider + Send> {
    match &cli.dev_key_file {
        Some(path) => {
            eprintln!("using a dev key file; never for real data");
            Box::new(DevFileKeyProvider::new(path.clone()))
        }
        None => Box::new(KeychainKeyProvider::new(cli.keychain_account.clone())),
    }
}

/// The store, opened directly, with the lock that keeps a daemon from opening it meanwhile.
struct Direct {
    store: Store,
    _lock: StoreLock,
}

/// How a command reaches the data: through the daemon, or directly.
enum Access {
    Daemon(kudu_daemon::client::Client),
    Direct(Box<Direct>),
}

fn open_direct(cli: &Cli) -> CliResult<Direct> {
    let paths = store_paths(cli)?;
    std::fs::create_dir_all(&paths.dir)?;
    let lock = lock::try_lock(&paths.lock)?.ok_or_else(|| {
        format!(
            "a daemon holds this store but isn't answering on its socket; check `{BIN} status` \
             or its log"
        )
    })?;
    let keys = key_provider(cli);
    let store = Store::open(&paths.db, keys.as_ref())?;
    Ok(Direct { store, _lock: lock })
}

fn daemon_client(cli: &Cli) -> CliResult<Option<kudu_daemon::client::Client>> {
    Ok(kudu_daemon::client::Client::connect(&store_paths(cli)?)?)
}

fn access(cli: &Cli) -> CliResult<Access> {
    if let Some(c) = daemon_client(cli)? {
        return Ok(Access::Daemon(c));
    }
    Ok(Access::Direct(Box::new(open_direct(cli)?)))
}

/// Fixture commands write or read a store as fixtures; they never share one with a daemon.
fn refuse_if_daemon(cli: &Cli, what: &str) -> CliResult<()> {
    if daemon_client(cli)?.is_some() {
        return Err(format!(
            "a daemon is recording into this store; `{what}` works on a separate one (--db)"
        )
        .into());
    }
    let _ = (cli, what);
    Ok(())
}

fn call(client: &mut kudu_daemon::client::Client, req: Request) -> CliResult<serde_json::Value> {
    let resp: Response = client.request(&req)?;
    if resp.ok {
        Ok(resp.data.unwrap_or_default())
    } else {
        Err(resp
            .error
            .unwrap_or_else(|| "the daemon refused".into())
            .into())
    }
}

fn resolve_host(cli: &Cli, store: &Store) -> CliResult<String> {
    if let Some(h) = &cli.host {
        return Ok(h.clone());
    }
    if let Some(h) = store.setting::<String>(kudu_daemon::service::SETTING_HOST)? {
        return Ok(h);
    }
    store
        .hosts()?
        .into_iter()
        .next()
        .ok_or_else(|| "the store has no hosts yet".into())
}

/// The time zone and metrics config a store was last written with: `FixedOffset` from the
/// `"utc_offset_min"` setting if `ingest` wrote one, else the OS's local zone; `MetricsConfig`
/// from `"metrics_config"` if present, else its default.
fn tz_and_config(store: &Store) -> CliResult<(Box<dyn TimeZone>, MetricsConfig)> {
    let tz: Box<dyn TimeZone> = match store.setting::<i32>(SETTING_UTC_OFFSET_MIN)? {
        Some(v) => Box::new(FixedOffset::minutes(v)),
        None => Box::new(LocalZone),
    };
    let cfg = store
        .setting::<MetricsConfig>(SETTING_METRICS_CONFIG)?
        .unwrap_or_default();
    Ok((tz, cfg))
}

fn parse_persona(s: &str) -> CliResult<PersonaId> {
    PersonaId::parse(s).ok_or_else(|| {
        format!("unknown persona {s:?}: expected multi-hat, freelancer or employee").into()
    })
}

fn parse_day(tz: &dyn TimeZone, s: &str) -> CliResult<Date> {
    if s == "today" {
        return Ok(local(tz, now_ms()).date);
    }
    Date::parse(s).ok_or_else(|| format!("invalid day {s:?}: expected YYYY-MM-DD or today").into())
}

/// `--day last` ends a day at this local hour the next morning, so a nightly report run after
/// midnight still means the evening just worked.
const DAY_ENDS_AT_HOUR: Ms = 5;
/// How many days `--day last` looks back for one with activity.
const LAST_DAY_LOOKBACK: i64 = 14;

/// The latest day `--day last` may name (the local day of `now` minus [`DAY_ENDS_AT_HOUR`]), and
/// the range it looks for activity in.
fn last_day_window(tz: &dyn TimeZone, now: Ms) -> (Date, Ms, Ms) {
    let latest = local(tz, now - DAY_ENDS_AT_HOUR * HOUR_MS).date;
    let first = Date::from_days(latest.days() - (LAST_DAY_LOOKBACK - 1));
    (
        latest,
        local_midnight(tz, first),
        local_midnight(tz, latest.succ()),
    )
}

/// The last day up to `latest` with active time, or `latest` itself when none has any.
fn pick_last_day(latest: Date, active_by_day: &std::collections::BTreeMap<String, Ms>) -> Date {
    active_by_day
        .iter()
        .filter(|(_, ms)| **ms > 0)
        .filter_map(|(d, _)| Date::parse(d))
        .filter(|d| d.days() <= latest.days())
        .max_by_key(|d| d.days())
        .unwrap_or(latest)
}

/// Turns `--day last` into a date (YYYY-MM-DD); any other value passes through.
fn resolve_last_day(
    cli: &Cli,
    access: &mut Access,
    day: Option<String>,
) -> CliResult<Option<String>> {
    if day.as_deref() != Some("last") {
        return Ok(day);
    }
    let (m, latest): (Metrics, Date) = match access {
        Access::Daemon(c) => {
            let (latest, from_ms, to_ms) = last_day_window(&LocalZone, now_ms());
            let v = call(
                c,
                Request::Metrics {
                    from_ms,
                    to_ms,
                    host: cli.host.clone(),
                },
            )?;
            (serde_json::from_value(v)?, latest)
        }
        Access::Direct(d) => {
            let host = resolve_host(cli, &d.store)?;
            let (tz, cfg) = tz_and_config(&d.store)?;
            let (latest, from_ms, to_ms) = last_day_window(tz.as_ref(), now_ms());
            (
                metrics::compute(&d.store, &host, from_ms, to_ms, &cfg, tz.as_ref())?,
                latest,
            )
        }
    };
    Ok(Some(pick_last_day(latest, &m.active_by_day).to_string()))
}

fn metrics_config_from(s: &Settings) -> MetricsConfig {
    MetricsConfig {
        working_hours: WorkingHours {
            weekdays: s.working_hours.weekdays,
            start_min: s.working_hours.start_min,
            end_min: s.working_hours.end_min,
        },
        focus_max_interruption_ms: s.focus_max_interruption_ms,
        focus_min_block_ms: s.focus_min_block_ms,
    }
}

// ---------------------------------------------------------------------------------------
// The daemon and its login item.

#[cfg(unix)]
fn cmd_daemon(
    cli: &Cli,
    test_notifications: bool,
    flush_every_ms: i64,
    _supervise: bool,
    test_frontmost: Option<String>,
) -> CliResult<()> {
    // launchd keeps the daemon alive on macOS; `--supervise` is Windows' login item.
    kudu_daemon::run::run(kudu_daemon::run::DaemonOptions {
        db: db_path(cli)?,
        keys: key_provider(cli),
        host: cli.host.clone(),
        test_notifications,
        flush_every_ms,
        test_frontmost,
    })?;
    Ok(())
}

/// The store options this run was given, to pass on to a daemon started from it.
#[cfg(any(windows, target_os = "macos"))]
fn store_args(cli: &Cli) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(db) = &cli.db {
        args.push("--db".into());
        args.push(db.display().to_string());
    }
    if let Some(k) = &cli.dev_key_file {
        args.push("--dev-key-file".into());
        args.push(k.display().to_string());
    }
    if cli.keychain_account != "default" {
        args.push("--keychain-account".into());
        args.push(cli.keychain_account.clone());
    }
    args
}

/// Where the supervisor writes the daemon's output: the default log for the default store,
/// beside the database for any other.
#[cfg(windows)]
fn daemon_log(cli: &Cli) -> CliResult<PathBuf> {
    if cli.db.is_none() {
        return Ok(paths::default_log()?);
    }
    Ok(store_paths(cli)?.dir.join(kudu_brand::LOG_FILE))
}

#[cfg(windows)]
fn cmd_daemon(
    cli: &Cli,
    test_notifications: bool,
    flush_every_ms: i64,
    supervise: bool,
    test_frontmost: Option<String>,
) -> CliResult<()> {
    if supervise {
        let mut args = store_args(cli);
        args.push("daemon".into());
        if test_notifications {
            args.push("--test-notifications".into());
        }
        if flush_every_ms != 5000 {
            args.push("--flush-every-ms".into());
            args.push(flush_every_ms.to_string());
        }
        let exe = std::env::current_exe()?;
        if kudu_daemon::win::has_console_window() {
            // Started from the Run key (or Explorer), with a console window of its own: start
            // again with none, and let this one (and its window) go.
            let mut again = args.clone();
            again.push("--supervise".into());
            kudu_daemon::winlogin::start(&exe, &again)?;
            return Ok(());
        }
        kudu_daemon::run::supervise(exe, args, daemon_log(cli)?)?;
        return Ok(());
    }
    kudu_daemon::run::run(kudu_daemon::run::DaemonOptions {
        db: db_path(cli)?,
        keys: key_provider(cli),
        host: cli.host.clone(),
        test_notifications,
        flush_every_ms,
        test_frontmost,
    })?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn cmd_install(
    cli: &Cli,
    label: &str,
    allow_unbundled: bool,
    log: Option<PathBuf>,
    test_notifications: bool,
) -> CliResult<()> {
    use kudu_daemon::launchd::{self, Agent};
    let exe = std::env::current_exe()?.canonicalize()?;
    if !launchd::inside_app_bundle(&exe) && !allow_unbundled {
        return Err(format!(
            "{} is not inside {app}. Run scripts/install-macos.sh, which builds, signs and \
             installs ~/Applications/{app} and then runs its `{BIN} install`, so the \
             Accessibility grant and the Keychain rule apply to the daemon.",
            exe.display(),
            app = ACTIVE.app_bundle,
        )
        .into());
    }
    // The dev install made before the rename moves over first, if there is one. Only the
    // default store, under this build's own label: a test install never touches it.
    let migrated = if cli.db.is_none()
        && cli.dev_key_file.is_none()
        && cli.keychain_account == "default"
        && label == ACTIVE.launchd_label()
    {
        migrate_old_install(cli)?
    } else {
        None
    };
    let paths = store_paths(cli)?;
    paths.ensure_dir()?;
    approve_key_for_daemon(cli, &exe)?;
    let mut args = vec!["daemon".to_string()];
    if let Some(db) = &cli.db {
        args.push("--db".into());
        args.push(db.display().to_string());
    }
    if let Some(k) = &cli.dev_key_file {
        args.push("--dev-key-file".into());
        args.push(k.display().to_string());
    }
    if cli.keychain_account != "default" {
        args.push("--keychain-account".into());
        args.push(cli.keychain_account.clone());
    }
    if test_notifications {
        args.push("--test-notifications".into());
    }
    let agent = Agent {
        label: label.to_string(),
        program: exe,
        args,
        log: match log {
            Some(l) => l,
            None => paths::default_log()?,
        },
    };
    register_browsers(cli, label, &agent.program)?;
    if launchd::loaded(label) {
        println!("stopping the daemon that is running (it flushes first)");
    }
    let plist = launchd::install(&agent, &paths.lock)?;
    println!("login item: {} (label {label})", plist.display());
    // Wait for the socket.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Some(mut c) = kudu_daemon::client::Client::connect(&paths)? {
            let st: StatusReport = serde_json::from_value(call(&mut c, Request::Status)?)?;
            print_daemon_status(&st);
            print_install_verdict(&st);
            if migrated.is_some() {
                println!(
                    "\nAccessibility must now be granted to {name}: System Preferences → Security \
                     & Privacy → Privacy → Accessibility, click the lock, tick \"{name}\" (or + and \
                     add ~/Applications/{app}). Remove \"{old}\" from that list: it is gone.",
                    name = ACTIVE.display_name,
                    app = ACTIVE.app_bundle,
                    old = kudu_brand::LEGACY_DISPLAY_NAME,
                );
            }
            return Ok(());
        }
        if std::time::Instant::now() > deadline {
            return Err(format!(
                "the daemon did not answer within 20 s; see its log at {}",
                agent.log.display()
            )
            .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// Moves the old dev install over (`kudu_daemon::migrate`), printing what it does. Stops the
/// install, with nothing changed, if it can't.
#[cfg(target_os = "macos")]
fn migrate_old_install(cli: &Cli) -> CliResult<Option<kudu_daemon::migrate::Report>> {
    use kudu_daemon::migrate::{self, Layout, System};
    let layout = Layout::macos(&paths::home()?, &ACTIVE);
    let old_keys = KeychainKeyProvider::with_service(
        kudu_brand::LEGACY_KEYCHAIN_SERVICE,
        cli.keychain_account.clone(),
    );
    let new_keys = KeychainKeyProvider::new(cli.keychain_account.clone());
    let report = migrate::migrate(&layout, &System, &old_keys, &new_keys, &mut |s| {
        println!("{s}")
    })?;
    if let Some(r) = &report {
        println!(
            "moved the old {} install over to {}:",
            kudu_brand::LEGACY_DISPLAY_NAME,
            ACTIVE.display_name
        );
        for line in &r.done {
            println!("  {line}");
        }
        for w in &r.warnings {
            println!("  warning: {w}");
        }
    }
    Ok(report)
}

/// Windows: copies the binary to the install folder, reads or creates the key in Credential
/// Manager, writes the login item (a value in HKCU's Run key) and starts the daemon under its
/// supervisor. No admin rights and no dialog.
#[cfg(windows)]
fn cmd_install(
    cli: &Cli,
    label: &str,
    _allow_unbundled: bool,
    _log: Option<PathBuf>,
    test_notifications: bool,
) -> CliResult<()> {
    use kudu_daemon::winlogin;
    let paths = store_paths(cli)?;
    paths.ensure_dir()?;
    let keys = key_provider(cli);
    let (_key, created) = kudu_core::key::load_or_create(keys.as_ref())?;
    println!(
        "key: {} in {}",
        if created { "created" } else { "found" },
        keys.describe()
    );
    // A daemon already running for this store (an older build, say) stops first, so its
    // binary can be replaced.
    if winlogin::stop_daemon(&paths, std::time::Duration::from_secs(20))? {
        println!("stopped the daemon that was running");
    }
    let exe = winlogin::installed_exe(&ACTIVE, label)?;
    winlogin::install_binary(&std::env::current_exe()?, &exe)?;
    println!("binary: {}", exe.display());
    register_browsers(cli, label, &exe)?;
    let mut args = store_args(cli);
    args.push("daemon".into());
    if test_notifications {
        args.push("--test-notifications".into());
    }
    args.push("--supervise".into());
    let command = winlogin::login_command(&exe, &args);
    kudu_daemon::win::set_run_value(label, &command)?;
    println!(
        "login item: HKCU\\{}\\{label} = {command}",
        kudu_daemon::win::RUN_KEY
    );
    let pid = winlogin::start(&exe, &args)?;
    println!("started the supervisor (pid {pid})");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if let Some(mut c) = kudu_daemon::client::Client::connect(&paths)? {
            let st: StatusReport = serde_json::from_value(call(&mut c, Request::Status)?)?;
            print_daemon_status(&st);
            print_install_verdict(&st);
            return Ok(());
        }
        if std::time::Instant::now() > deadline {
            return Err(format!(
                "the daemon did not answer within 20 s; see its log at {}",
                daemon_log(cli)?.display()
            )
            .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn cmd_install(
    _cli: &Cli,
    _label: &str,
    _allow_unbundled: bool,
    _log: Option<PathBuf>,
    _t: bool,
) -> CliResult<()> {
    Err("there is no login item on this OS".into())
}

/// Registers the browser extension's native-messaging host with every installed Chromium
/// browser (docs/BROWSER_EXTENSION.md). Only for the real install: a test label or another
/// store never touches the browsers' folders.
#[cfg(any(target_os = "macos", windows))]
fn register_browsers(cli: &Cli, label: &str, exe: &std::path::Path) -> CliResult<()> {
    if cli.db.is_some() || label != ACTIVE.launchd_label() {
        println!("browser extension: host not registered (a test install)");
        return Ok(());
    }
    let Some(origin) = ACTIVE.extension_origin() else {
        return Ok(());
    };
    let host = ACTIVE.native_messaging_host();
    #[cfg(target_os = "macos")]
    let registered = {
        let home = paths::home()?;
        let apps = [PathBuf::from("/Applications"), home.join("Applications")];
        kudu_daemon::browsers::register_mac(&home, &apps, host, exe, &origin)?
    };
    #[cfg(windows)]
    let registered = {
        let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
        let dir = exe.parent().ok_or("the installed binary has no folder")?;
        kudu_daemon::browsers::register_windows(
            std::path::Path::new(&local),
            dir,
            host,
            exe,
            &origin,
        )?
    };
    if registered.is_empty() {
        println!(
            "browser extension: no Chrome, Edge, Brave or Arc found; install one, then run the \
             install again"
        );
    }
    for r in &registered {
        println!("browser extension host: {} ({})", r.browser, r.location);
    }
    Ok(())
}

/// Removes the native-messaging host from every browser (only the real install's).
#[cfg(any(target_os = "macos", windows))]
fn unregister_browsers(label: &str) -> CliResult<()> {
    if label != ACTIVE.launchd_label() {
        return Ok(());
    }
    let host = ACTIVE.native_messaging_host();
    #[cfg(target_os = "macos")]
    let removed: Vec<String> = kudu_daemon::browsers::unregister_mac(&paths::home()?, host)?
        .into_iter()
        .map(|p| p.display().to_string())
        .collect();
    #[cfg(windows)]
    let removed: Vec<String> = {
        let exe = kudu_daemon::winlogin::installed_exe(&ACTIVE, label)?;
        let dir = exe.parent().ok_or("the installed binary has no folder")?;
        kudu_daemon::browsers::unregister_windows(dir, host)?
    };
    for r in removed {
        println!("removed the browser extension host {r}");
    }
    Ok(())
}

/// How many times `install` asks macOS to let the daemon read the key before giving up.
#[cfg(target_os = "macos")]
const KEY_APPROVALS: usize = 3;

/// Reads (or creates) the key in the foreground, where macOS may ask you to approve this build,
/// then checks that the installed binary can read it **with no dialog**, as the daemon will.
///
/// macOS keys the approval to the build's code hash (the item's partition list: `cdhash:…`
/// for code signed without an Apple Team ID). "Always Allow" adds it there; "Allow" lets only
/// the process that asked read the key, once. So a foreground read can succeed while the daemon
/// then can't ("The user name or passphrase you entered is not correct"), which is what the
/// reinstall of 15 Oct did. The check catches that before the running daemon is replaced.
#[cfg(target_os = "macos")]
fn approve_key_for_daemon(cli: &Cli, exe: &std::path::Path) -> CliResult<()> {
    let keys = key_provider(cli);
    for attempt in 1..=KEY_APPROVALS {
        let (_key, created) = kudu_core::key::load_or_create(keys.as_ref())?;
        if attempt == 1 {
            println!(
                "key: {} in {}",
                if created { "created" } else { "found" },
                keys.describe()
            );
        }
        let mut check = std::process::Command::new(exe);
        check.args(store_args(cli)).arg("check-key");
        let out = check.output()?;
        if out.status.success() {
            println!("key: the daemon can read it without asking");
            return Ok(());
        }
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        println!(
            "key: macOS let this command read the key, but not the daemon ({why}).\n  In the \
             Keychain dialog, enter your password and choose \"Always Allow\", not \"Allow\": \
             only \"Always Allow\" covers the daemon."
        );
        if attempt < KEY_APPROVALS {
            println!("  Asking again ({} of {KEY_APPROVALS}).", attempt + 1);
        }
    }
    Err(format!(
        "the daemon could not read the key after {KEY_APPROVALS} approvals. Nothing was changed: \
         the daemon that was running still is. Run the install again and choose \"Always \
         Allow\" in the Keychain dialog."
    )
    .into())
}

/// The last lines of `install`: whether recording works, and what to do if it doesn't.
#[cfg(any(windows, target_os = "macos"))]
fn print_install_verdict(st: &StatusReport) {
    println!();
    match (&st.store_error, &st.paused) {
        (Some(e), _) => println!(
            "RECORDING: NO. The daemon could not open the store: {e}\n  Run the install again; \
             if macOS asks about the Keychain, choose \"Always Allow\"."
        ),
        (None, Some(_)) => println!("RECORDING: paused (`{BIN} resume` to start again)."),
        (None, None) => println!("RECORDING: YES. The daemon opened the store and is recording."),
    }
    match st.accessibility {
        Some(true) => {
            println!("ACCESSIBILITY: granted (window titles and documents are recorded).")
        }
        Some(false) => println!(
            "ACCESSIBILITY: NOT granted, so window titles and documents are not recorded (apps, \
             idle, lock and sleep are).\n  System Preferences → Security & Privacy → Privacy → \
             Accessibility, click the lock, then tick \"{name}\". If \"{name}\" is already \
             ticked, untick it and tick it again: macOS can keep a tick for an older build. \
             `{BIN} status` shows the grant within 30 seconds; no reinstall is needed.",
            name = ACTIVE.display_name
        ),
        None => {}
    }
}

/// Reads the key with no dialog allowed, as the daemon does; exits 1 with the reason if it
/// can't.
fn cmd_check_key(cli: &Cli) -> CliResult<()> {
    #[cfg(target_os = "macos")]
    kudu_daemon::run::keychain_without_ui();
    let keys = key_provider(cli);
    match keys.load()? {
        Some(_) => Ok(()),
        None => Err(format!("there is no key in {}", keys.describe()).into()),
    }
}

#[cfg(target_os = "macos")]
fn cmd_uninstall(cli: &Cli, label: &str) -> CliResult<()> {
    let lock = store_paths(cli)?.lock;
    unregister_browsers(label)?;
    match kudu_daemon::launchd::uninstall(label, Some(&lock))? {
        Some(p) => println!("stopped the daemon and removed {}", p.display()),
        None => println!("no login item {label} was installed"),
    }
    println!("your data is still there; `{BIN} wipe --yes` deletes it and its key");
    Ok(())
}

/// Windows: removes the login item, stops the daemon (it flushes first) and its supervisor,
/// and removes the installed binary. The data and the key stay (`wipe` removes them).
#[cfg(windows)]
fn cmd_uninstall(cli: &Cli, label: &str) -> CliResult<()> {
    use kudu_daemon::winlogin;
    unregister_browsers(label)?;
    match kudu_daemon::win::delete_run_value(label)? {
        true => println!("removed the login item {label}"),
        false => println!("no login item {label} was installed"),
    }
    let paths = store_paths(cli)?;
    if winlogin::stop_daemon(&paths, std::time::Duration::from_secs(20))? {
        println!("stopped the daemon (it flushed first)");
    }
    let exe = winlogin::installed_exe(&ACTIVE, label)?;
    let me = std::env::current_exe()?;
    if exe.exists() {
        // The supervisor exits once the daemon has; give it a moment to let go of the file.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match std::fs::remove_file(&exe) {
                Ok(()) => {
                    println!("removed {}", exe.display());
                    // Its folder, and the install folder above a test label's, once empty.
                    for dir in exe.ancestors().skip(1).take(2) {
                        if dir.starts_with(paths::windows_install_dir(&ACTIVE)?) {
                            let _ = std::fs::remove_dir(dir);
                        }
                    }
                    break;
                }
                Err(_) if me.canonicalize().ok() == exe.canonicalize().ok() => {
                    println!(
                        "{} is running this command; delete it afterwards",
                        exe.display()
                    );
                    break;
                }
                Err(e) if std::time::Instant::now() > deadline => {
                    println!("could not remove {}: {e}", exe.display());
                    break;
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
            }
        }
    }
    println!("your data is still there; `{BIN} wipe --yes` deletes it and its key");
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn cmd_uninstall(_cli: &Cli, _label: &str) -> CliResult<()> {
    Err("there is no login item on this OS".into())
}

fn cmd_probe(cli: &Cli, all: bool, json: bool, seconds: Option<u64>) -> CliResult<()> {
    let Some(mut c) = daemon_client(cli)? else {
        return Err(format!(
            "no daemon is running for this store (`{BIN} install`, or `{BIN} daemon` in a terminal)"
        )
        .into());
    };
    let deadline = seconds.map(|s| std::time::Instant::now() + std::time::Duration::from_secs(s));
    if let Some(s) = seconds {
        c.set_timeout(Some(std::time::Duration::from_secs(s.max(1))))?;
    }
    if !json {
        eprintln!("recorded events, as stored (Ctrl-C to stop):");
    }
    let result = c.probe(all, |ev| {
        if json {
            println!("{}", serde_json::to_string(&ev).unwrap_or_default());
        } else {
            let t = local(&LocalZone, ev.ts);
            println!(
                "{}  {:<7} {:<10} {}",
                render::clock(t.ms_of_day),
                ev.kind,
                ev.outcome,
                ev.text
            );
        }
        deadline.is_none_or(|d| std::time::Instant::now() < d)
    });
    match result {
        Ok(()) => Ok(()),
        // The --seconds timeout ends the stream with a read timeout: that is success.
        Err(e)
            if seconds.is_some()
                && matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
        {
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

// ---------------------------------------------------------------------------------------
// Fixture commands (development).

fn cmd_ingest(cli: &Cli, persona: &str, seed: Option<u64>) -> CliResult<()> {
    refuse_if_daemon(cli, "ingest")?;
    let persona_id = parse_persona(persona)?;
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let w: Week = week(persona_id, seed);
    let direct = open_direct(cli)?;
    let mut rec = Recorder::new(direct.store)?;
    rec.set_user_exclusions(
        &w.settings.user_excluded_apps,
        &w.settings.user_excluded_domains,
        w.from_ms,
    )?;

    let start = std::time::Instant::now();
    let mut signals = 0u64;
    for s in w.signals() {
        rec.signal(&s)?;
        signals += 1;
        if signals.is_multiple_of(1000) {
            rec.flush()?;
        }
    }
    rec.flush()?;
    let store = rec.into_store()?;

    store.set_setting(SETTING_UTC_OFFSET_MIN, &w.settings.tz_offset_min)?;
    store.set_setting(SETTING_METRICS_CONFIG, &metrics_config_from(&w.settings))?;
    store.set_setting(
        zone::SETTING_FIXTURE,
        &serde_json::json!({
            "persona": persona_id.slug(),
            "seed": seed,
            "from_ms": w.from_ms,
            "to_ms": w.to_ms,
        }),
    )?;

    let events = store.events(&w.host, w.from_ms, w.to_ms)?.len();
    let elapsed = start.elapsed().as_secs_f64();
    println!("persona: {}", persona_id.slug());
    println!("signals fed: {signals}");
    println!("events stored: {events}");
    println!("seconds: {elapsed:.2}");
    Ok(())
}

fn cmd_fixture(persona: &str, seed: Option<u64>, out: Option<PathBuf>) -> CliResult<()> {
    let persona_id = parse_persona(persona)?;
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let w = week(persona_id, seed);
    match out {
        Some(path) => {
            let mut f = std::fs::File::create(&path)?;
            kudu_fixtures::write_jsonl(&w, &mut f)?;
        }
        None => {
            let mut stdout = std::io::stdout();
            kudu_fixtures::write_jsonl(&w, &mut stdout)?;
        }
    }
    Ok(())
}

/// Returns whether the week matched its key (every field printed `ok`).
fn cmd_key(cli: &Cli, persona: &str, seed: Option<u64>) -> CliResult<bool> {
    refuse_if_daemon(cli, "key")?;
    let persona_id = parse_persona(persona)?;
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let w = week(persona_id, seed);
    let direct = open_direct(cli)?;
    let tz = FixedOffset::minutes(w.settings.tz_offset_min);
    let cfg = metrics_config_from(&w.settings);
    let m = metrics::compute(&direct.store, &w.host, w.from_ms, w.to_ms, &cfg, &tz)?;
    let diffs = compare::compare(&m, &w.key);

    let mut ok = true;
    for field in compare::FIELDS {
        let lines: Vec<&String> = diffs
            .iter()
            .filter(|d| d.starts_with(&format!("{field}:")) || d.starts_with(&format!("{field}[")))
            .collect();
        if lines.is_empty() {
            println!("ok {field}");
        } else {
            ok = false;
            for l in lines {
                println!("MISMATCH {l}");
            }
        }
    }
    Ok(ok)
}

// ---------------------------------------------------------------------------------------
// Reading and managing the data: through the daemon when it runs, directly otherwise.

/// `[from, to)` for the metrics flags, in `tz`.
fn metrics_range(
    tz: &dyn TimeZone,
    store: Option<&Store>,
    day: Option<String>,
    from: Option<String>,
    to: Option<String>,
) -> CliResult<(Ms, Ms)> {
    if let Some(d) = day {
        return Ok(zone::day_range(tz, parse_day(tz, &d)?));
    }
    if from.is_some() || to.is_some() {
        let f = from.ok_or("--from requires --to")?;
        let t = to.ok_or("--to requires --from")?;
        let fd = parse_day(tz, &f)?;
        let td = parse_day(tz, &t)?;
        return Ok((local_midnight(tz, fd), local_midnight(tz, td.succ())));
    }
    zone::week_range(store, tz)
}

fn cmd_metrics(
    cli: &Cli,
    day: Option<String>,
    from: Option<String>,
    to: Option<String>,
    week: bool,
    json: bool,
) -> CliResult<()> {
    let _ = week; // `--week` and no flags mean the same thing.
    let mut a = access(cli)?;
    let day = resolve_last_day(cli, &mut a, day)?;
    let (m, tz): (Metrics, Box<dyn TimeZone>) = match a {
        Access::Daemon(mut c) => {
            let (from_ms, to_ms) = metrics_range(&LocalZone, None, day, from, to)?;
            let v = call(
                &mut c,
                Request::Metrics {
                    from_ms,
                    to_ms,
                    host: cli.host.clone(),
                },
            )?;
            (serde_json::from_value(v)?, Box::new(LocalZone))
        }
        Access::Direct(d) => {
            let host = resolve_host(cli, &d.store)?;
            let (tz, cfg) = tz_and_config(&d.store)?;
            let (from_ms, to_ms) = metrics_range(tz.as_ref(), Some(&d.store), day, from, to)?;
            let m = metrics::compute(&d.store, &host, from_ms, to_ms, &cfg, tz.as_ref())?;
            (m, tz)
        }
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&m)?);
    } else {
        render::print_metrics(&m, tz.as_ref());
    }
    Ok(())
}

fn cmd_timeline(cli: &Cli, day: Option<String>, json: bool) -> CliResult<()> {
    let (segs, tz) = day_segments(cli, day)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&segs)?);
    } else {
        render::print_timeline(&segs, tz.as_ref());
    }
    Ok(())
}

/// One day's timeline (today by default), through the daemon or from the store.
fn day_segments(cli: &Cli, day: Option<String>) -> CliResult<(Vec<Segment>, Box<dyn TimeZone>)> {
    let mut a = access(cli)?;
    let day = resolve_last_day(cli, &mut a, day)?;
    let (segs, tz): (Vec<Segment>, Box<dyn TimeZone>) = match a {
        Access::Daemon(mut c) => {
            let date = match day {
                Some(d) => parse_day(&LocalZone, &d)?,
                None => local(&LocalZone, now_ms()).date,
            };
            let (from_ms, to_ms) = zone::day_range(&LocalZone, date);
            let v = call(
                &mut c,
                Request::Timeline {
                    from_ms,
                    to_ms,
                    host: cli.host.clone(),
                },
            )?;
            (serde_json::from_value(v)?, Box::new(LocalZone))
        }
        Access::Direct(d) => {
            let host = resolve_host(cli, &d.store)?;
            let (tz, _cfg) = tz_and_config(&d.store)?;
            let date = match day {
                Some(day) => parse_day(tz.as_ref(), &day)?,
                None => zone::default_day(&d.store, tz.as_ref())?,
            };
            let (from, to) = zone::day_range(tz.as_ref(), date);
            (metrics::timeline(&d.store, &host, from, to)?, tz)
        }
    };
    Ok((segs, tz))
}

/// Time per known tool for one day (the registry shipped in the binary, `kudu_core::tools`), and
/// the "preferred for" table (I5) when the daemon or store can say it.
fn cmd_tools(cli: &Cli, day: Option<String>, json: bool) -> CliResult<()> {
    let (segs, _tz) = day_segments(cli, day.clone())?;
    let report = kudu_core::tools::report(kudu_core::tools::Registry::builtin(), &segs);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("{report}");
        if let (Some(first), Some(last)) = (segs.first(), segs.last()) {
            let mut a = access(cli)?;
            let m: Option<Metrics> = match &mut a {
                Access::Daemon(c) => call(
                    c,
                    Request::Metrics {
                        from_ms: first.start,
                        to_ms: last.end,
                        host: cli.host.clone(),
                    },
                )
                .ok()
                .and_then(|v| serde_json::from_value(v).ok()),
                Access::Direct(d) => {
                    let host = resolve_host(cli, &d.store)?;
                    let (tz, cfg) = tz_and_config(&d.store)?;
                    metrics::compute(&d.store, &host, first.start, last.end, &cfg, tz.as_ref()).ok()
                }
            };
            if let Some(m) = m.filter(|m| !m.preferred_for.is_empty()) {
                render::print_preferred_for(&m.preferred_for);
            }
        }
    }
    Ok(())
}

fn cmd_delete(
    cli: &Cli,
    last_hour: bool,
    today: bool,
    from: Option<String>,
    to: Option<String>,
) -> CliResult<()> {
    let modes = last_hour as u8 + today as u8 + (from.is_some() || to.is_some()) as u8;
    if modes != 1 {
        return Err("delete needs exactly one of --last-hour, --today or --from/--to".into());
    }
    let range = |tz: &dyn TimeZone| -> CliResult<(Ms, Ms)> {
        let now = now_ms();
        Ok(if last_hour {
            (now - HOUR_MS, now)
        } else if today {
            zone::day_range(tz, local(tz, now).date)
        } else {
            let f = from.clone().ok_or("--from requires --to")?;
            let t = to.clone().ok_or("--to requires --from")?;
            (zone::parse_datetime(tz, &f)?, zone::parse_datetime(tz, &t)?)
        })
    };
    // Typed here: without the daemon's arm (Windows until I3) nothing else says what `into` makes.
    let (deleted, trimmed, split): (serde_json::Value, serde_json::Value, serde_json::Value) =
        match access(cli)? {
            Access::Daemon(mut c) => {
                let (from_ms, to_ms) = range(&LocalZone)?;
                let v = call(&mut c, Request::Delete { from_ms, to_ms })?;
                (
                    v["deleted"].clone(),
                    v["trimmed"].clone(),
                    v["split"].clone(),
                )
            }
            Access::Direct(d) => {
                let mut rec = Recorder::new(d.store)?;
                let (tz, _cfg) = tz_and_config(rec.store())?;
                let (from_ms, to_ms) = range(tz.as_ref())?;
                let r = rec.delete_range(from_ms, to_ms, now_ms())?;
                (r.deleted.into(), r.trimmed.into(), r.split.into())
            }
        };
    println!("deleted: {deleted}");
    println!("trimmed: {trimmed}");
    println!("split: {split}");
    Ok(())
}

fn cmd_export(cli: &Cli, out: Option<PathBuf>) -> CliResult<()> {
    let mut sink: Box<dyn std::io::Write> = match &out {
        Some(path) => Box::new(std::fs::File::create(path)?),
        None => Box::new(std::io::stdout()),
    };
    let count = match access(cli)? {
        Access::Daemon(mut c) => {
            let v = call(&mut c, Request::Export)?;
            serde_json::to_writer_pretty(&mut sink, &v)?;
            v["events"].as_array().map(|a| a.len() as u64).unwrap_or(0)
        }
        Access::Direct(d) => d.store.export_json(&mut sink)?,
    };
    eprintln!("events: {count}");
    Ok(())
}

fn cmd_wipe(cli: &Cli, yes: bool) -> CliResult<()> {
    if !yes {
        return Err("refusing to wipe without --yes (nothing was changed)".into());
    }
    if let Some(mut c) = daemon_client(cli)? {
        let v = call(&mut c, Request::Wipe)?;
        println!(
            "the daemon deleted the database and its key ({})",
            v["key_store"].as_str().unwrap_or("?")
        );
        println!(
            "it keeps recording, into an empty store with a new key; `{BIN} uninstall` stops it"
        );
        return Ok(());
    }
    let paths = store_paths(cli)?;
    let _lock = lock::try_lock(&paths.lock)?
        .ok_or("a daemon holds this store but isn't answering; stop it first")?;
    let keys = key_provider(cli);
    let existed: Vec<_> = kudu_core::store::database_files(&paths.db)
        .into_iter()
        .filter(|f| f.exists())
        .collect();
    kudu_core::store::wipe(&paths.db, keys.as_ref())?;
    if existed.is_empty() {
        println!("no database files existed at {}", paths.db.display());
    } else {
        for f in &existed {
            println!("removed {}", f.display());
        }
    }
    println!("removed the key from {}", keys.describe());
    Ok(())
}

fn cmd_pause(cli: &Cli, minutes: Option<u64>) -> CliResult<()> {
    match access(cli)? {
        Access::Daemon(mut c) => {
            call(&mut c, Request::Pause { minutes })?;
        }
        Access::Direct(d) => {
            let mut rec = Recorder::new(d.store)?;
            let now = now_ms();
            let until = minutes.map(|m| now + m as Ms * MINUTE_MS);
            rec.pause(now, until)?;
        }
    }
    match minutes {
        Some(m) => println!("paused for {m} minutes"),
        None => println!("paused"),
    }
    Ok(())
}

fn cmd_resume(cli: &Cli) -> CliResult<()> {
    match access(cli)? {
        Access::Daemon(mut c) => {
            call(&mut c, Request::Resume)?;
        }
        Access::Direct(d) => {
            let mut rec = Recorder::new(d.store)?;
            rec.resume(now_ms())?;
        }
    }
    println!("resumed");
    Ok(())
}

fn fmt_ago(now: Ms, then: Option<Ms>) -> String {
    match then {
        Some(t) => format!("{:.1} s ago", (now - t) as f64 / 1000.0),
        None => "never".into(),
    }
}

fn print_daemon_status(st: &StatusReport) {
    let up = (st.now_ms - st.started_ms) / 1000;
    println!(
        "daemon: running (pid {}, up {}h {:02}m {:02}s, {BIN} {})",
        st.pid,
        up / 3600,
        (up / 60) % 60,
        up % 60,
        st.version
    );
    println!("db: {}", st.db);
    println!("key store: {}", st.key_store);
    if let Some(e) = &st.store_error {
        println!("STORE NOT OPEN, nothing is recorded: {e}");
        println!(
            "  If this build may not read the key yet, run `{BIN} install` from {} once (it asks \
             you to approve) and the daemon picks the key up within a minute.",
            ACTIVE.app_bundle
        );
    }
    if let Some(v) = &st.sqlcipher {
        println!("sqlcipher version: {v}");
    }
    println!("host: {}", st.host);
    let recording = if st.store_error.is_some() {
        "no (store not open)".to_string()
    } else if let Some(p) = &st.paused {
        match p.until_ms {
            Some(u) => format!(
                "no, paused until {}",
                render::clock(local(&LocalZone, u).ms_of_day)
            ),
            None => format!("no, paused (`{BIN} resume`)"),
        }
    } else if st.locked {
        "no, the screen is locked".into()
    } else if st.asleep {
        "no, asleep".into()
    } else {
        "yes".into()
    };
    println!("recording: {recording}");
    match st.accessibility {
        Some(true) => println!("accessibility: granted (window titles and documents are recorded)"),
        Some(false) => {
            println!("accessibility: NOT granted");
            if let Some(h) = &st.accessibility_help {
                println!("  {h}");
            }
        }
        None => {}
    }
    if let Some(idle) = st.idle {
        println!("idle: {}", if idle { "yes" } else { "no" });
    }
    if let Some(f) = &st.frontmost {
        println!("frontmost: {f}");
    }
    if let Some(n) = st.events_stored {
        println!(
            "events: {n} stored, {} waiting for the next flush",
            st.pending
        );
    }
    println!(
        "writes: {} flushes, {} rows, {} pages; last flush {}",
        st.flushes,
        st.rows_written,
        st.pages_written,
        fmt_ago(st.now_ms, st.last_flush_ms)
    );
    println!(
        "signals: {} received; dropped while paused {}, while locked or asleep {}",
        st.signals, st.dropped_paused, st.dropped_locked
    );
    if let Some(w) = &st.watcher {
        println!("{}", watcher_line(w));
    }
    if st.browsers.is_empty() {
        println!("browser extension: no report since the daemon started");
    }
    for b in &st.browsers {
        let mut line = format!(
            "browser extension: {} ({} reports, last {}",
            b.browser,
            b.reports,
            fmt_ago(st.now_ms, b.last_report_ms)
        );
        if b.in_front {
            line += ", its tab is in front";
        }
        if b.refused > 0 {
            line += &format!(
                ", {} REFUSED: it sent a private or excluded page's address or title",
                b.refused
            );
        }
        println!("{line})");
    }
}

/// The watcher's line of `kudu status`. A gap between ticks across a sleep is the sleep; the
/// awake gap is the timer's own lateness, which the core's 5 s pulse must cover.
fn watcher_line(w: &serde_json::Value) -> String {
    let n = |k: &str| w[k].as_i64().unwrap_or(0);
    let mut line = format!("watcher: {} ticks", n("ticks"));
    if w.get("max_awake_gap_ms").is_some() {
        line += &format!(
            " (longest gap {}, {} while awake; {} late, {} while awake), {} sleeps, {} wakes",
            render::duration_ms(n("max_tick_gap_ms")),
            render::duration_ms(n("max_awake_gap_ms")),
            n("late_ticks"),
            n("late_awake_ticks"),
            n("sleeps"),
            n("wakes"),
        );
        if n("wakes_without_sleep") > 0 || n("wakes_at_unlock") > 0 {
            line += &format!(
                " ({} without a sleep, {} found at the unlock)",
                n("wakes_without_sleep"),
                n("wakes_at_unlock")
            );
        }
    } else {
        // A daemon from before I2b.
        line += &format!(
            " (longest gap {}, {} late)",
            render::duration_ms(n("max_tick_gap_ms")),
            n("late_ticks")
        );
    }
    line += &format!(
        ", {} app switches, {} window reads ({} failed), {} windows never read (browsers, excluded apps), {} clock jumps",
        n("activations"),
        n("window_reads"),
        n("window_read_failures"),
        n("windows_not_read"),
        n("clock_jumps")
    );
    line
}

/// The store's files on disk: the database and SQLite's companions beside it. The default
/// data folder holds nothing else with any size (a lock file and the socket, both empty), so
/// this is the data folder's size.
struct DiskUse {
    total_bytes: u64,
    database_bytes: u64,
    wal_bytes: u64,
    shm_bytes: u64,
}

fn disk_use(db: &std::path::Path) -> DiskUse {
    let size = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let files = kudu_core::store::database_files(db);
    let sizes: Vec<u64> = files.iter().map(|p| size(p)).collect();
    DiskUse {
        total_bytes: sizes.iter().sum(),
        database_bytes: sizes[0],
        wal_bytes: sizes[1],
        shm_bytes: sizes[2],
    }
}

impl DiskUse {
    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "total_bytes": self.total_bytes,
            "database_bytes": self.database_bytes,
            "wal_bytes": self.wal_bytes,
            "shm_bytes": self.shm_bytes,
        })
    }
}

fn disk_line(d: &DiskUse) -> String {
    format!(
        "disk: {} (database {}, WAL {}, shared memory {})",
        render::bytes(d.total_bytes),
        render::bytes(d.database_bytes),
        render::bytes(d.wal_bytes),
        render::bytes(d.shm_bytes)
    )
}

fn cmd_status(cli: &Cli, json: bool) -> CliResult<()> {
    if let Some(mut c) = daemon_client(cli)? {
        let mut v = call(&mut c, Request::Status)?;
        if json {
            if let Some(db) = v["db"].as_str() {
                let d = disk_use(std::path::Path::new(db));
                v["disk"] = d.json();
            }
            println!("{}", serde_json::to_string_pretty(&v)?);
        } else {
            let st: StatusReport = serde_json::from_value(v)?;
            print_daemon_status(&st);
            println!("{}", disk_line(&disk_use(std::path::Path::new(&st.db))));
            let s: SettingsReport = serde_json::from_value(call(&mut c, Request::Settings)?)?;
            print_settings(&s);
            print_old_install();
        }
        return Ok(());
    }
    let paths = store_paths(cli)?;
    let keys = key_provider(cli);
    let exists = std::fs::metadata(&paths.db)
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    if json {
        println!(
            "{}",
            serde_json::json!({
                "daemon": null,
                "db": paths.db,
                "exists": exists,
                "disk": disk_use(&paths.db).json(),
            })
        );
        return Ok(());
    }
    println!("daemon: not running for this store");
    print_old_install();
    println!("db: {}", paths.db.display());
    println!("key store: {}", keys.describe());
    println!("exists: {exists}");
    println!("{}", disk_line(&disk_use(&paths.db)));
    if !exists {
        return Ok(());
    }
    let d = open_direct(cli)?;
    let store = &d.store;
    println!("schema version: {}", store.schema_version()?);
    println!("sqlcipher version: {}", store.cipher_version()?);
    let hosts = store.hosts()?;
    println!(
        "hosts: {}",
        if hosts.is_empty() {
            "-".to_string()
        } else {
            hosts.join(", ")
        }
    );
    let total: i64 = store
        .connection()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
    println!("events: {total}");
    print_settings(&SettingsReport {
        excluded_apps: store
            .setting(recorder::SETTING_EXCLUDED_APPS)?
            .unwrap_or_default(),
        excluded_domains: store
            .setting(recorder::SETTING_EXCLUDED_DOMAINS)?
            .unwrap_or_default(),
        retention_days: store.setting(recorder::SETTING_RETENTION_DAYS)?,
        paused: store.setting(recorder::SETTING_PAUSE)?,
    });
    Ok(())
}

/// Names the dev install made before the rename, if any of it is still here. Never reads the
/// Keychain, so it never asks anything.
fn print_old_install() {
    #[cfg(target_os = "macos")]
    if let Ok(home) = paths::home() {
        use kudu_daemon::migrate::{detect, Layout, System};
        let l = Layout::macos(&home, &ACTIVE);
        let found = detect(&l, &System);
        if found.any() {
            println!(
                "OLD INSTALL: {}. `{BIN} install` (from ~/Applications/{}) moves it over.",
                found.describe(&l),
                ACTIVE.app_bundle
            );
        }
    }
    // Windows: the login item, as the Run key holds it.
    #[cfg(windows)]
    match kudu_daemon::win::run_value(ACTIVE.windows_run_value()) {
        Ok(Some(cmd)) => println!("login item: {cmd}"),
        Ok(None) => println!("login item: none (`{BIN} install` adds it)"),
        Err(_) => {}
    }
}

fn print_settings(s: &SettingsReport) {
    match &s.paused {
        Some(p) => println!(
            "paused: yes (since {}{})",
            p.since_ms,
            p.until_ms
                .map(|u| format!(", until {u}"))
                .unwrap_or_default()
        ),
        None => println!("paused: no"),
    }
    println!(
        "retention days: {}",
        s.retention_days
            .map(|d| d.to_string())
            .unwrap_or_else(|| "unlimited".to_string())
    );
    let list = |v: &[String]| {
        if v.is_empty() {
            "-".to_string()
        } else {
            v.join(", ")
        }
    };
    println!("excluded apps: {}", list(&s.excluded_apps));
    println!("excluded domains: {}", list(&s.excluded_domains));
}

fn cmd_exclude(cli: &Cli, app: Option<String>, domain: Option<String>) -> CliResult<()> {
    if app.is_none() && domain.is_none() {
        return Err("exclude needs --app or --domain".into());
    }
    let add = |apps: &mut Vec<String>, domains: &mut Vec<String>| {
        if let Some(a) = &app {
            if !apps.contains(a) {
                apps.push(a.clone());
            }
        }
        if let Some(d) = &domain {
            if !domains.contains(d) {
                domains.push(d.clone());
            }
        }
    };
    let (apps, domains) = match access(cli)? {
        Access::Daemon(mut c) => {
            let s: SettingsReport = serde_json::from_value(call(&mut c, Request::Settings)?)?;
            let (mut apps, mut domains) = (s.excluded_apps, s.excluded_domains);
            add(&mut apps, &mut domains);
            call(
                &mut c,
                Request::Exclude {
                    apps: apps.clone(),
                    domains: domains.clone(),
                },
            )?;
            (apps, domains)
        }
        Access::Direct(d) => {
            let mut rec = Recorder::new(d.store)?;
            let mut apps: Vec<String> = rec
                .store()
                .setting(recorder::SETTING_EXCLUDED_APPS)?
                .unwrap_or_default();
            let mut domains: Vec<String> = rec
                .store()
                .setting(recorder::SETTING_EXCLUDED_DOMAINS)?
                .unwrap_or_default();
            add(&mut apps, &mut domains);
            rec.set_user_exclusions(&apps, &domains, now_ms())?;
            (apps, domains)
        }
    };
    println!("excluded apps: {}", apps.join(", "));
    println!("excluded domains: {}", domains.join(", "));
    Ok(())
}

fn cmd_retention(cli: &Cli, days: Option<u32>, off: bool) -> CliResult<()> {
    if days.is_some() == off {
        return Err("retention needs exactly one of --days N or --off".into());
    }
    match access(cli)? {
        Access::Daemon(mut c) => {
            call(&mut c, Request::Retention { days })?;
        }
        Access::Direct(d) => {
            let mut rec = Recorder::new(d.store)?;
            rec.set_retention_days(days)?;
        }
    }
    match days {
        Some(d) => println!("retention: {d} days"),
        None => println!("retention: off"),
    }
    Ok(())
}

fn cmd_prune(cli: &Cli) -> CliResult<()> {
    let report: Option<(serde_json::Value, serde_json::Value, serde_json::Value)> =
        match access(cli)? {
            Access::Daemon(mut c) => {
                let v = call(&mut c, Request::Prune)?;
                v.get("deleted").map(|_| {
                    (
                        v["deleted"].clone(),
                        v["trimmed"].clone(),
                        v["split"].clone(),
                    )
                })
            }
            Access::Direct(d) => {
                let mut rec = Recorder::new(d.store)?;
                rec.apply_retention(now_ms())?
                    .map(|r| (r.deleted.into(), r.trimmed.into(), r.split.into()))
            }
        };
    match report {
        Some((d, t, s)) => println!("deleted: {d} trimmed: {t} split: {s}"),
        None => println!("no retention period set"),
    }
    Ok(())
}

/// Every name, as `(NAME, value)`, with this machine's paths filled in.
fn brand_vars() -> CliResult<Vec<(&'static str, String)>> {
    use kudu_brand::{DB_FILE, ENV_PREFIX, LOCK_FILE, LOG_FILE, SOCKET_FILE};
    let n = &ACTIVE;
    let data = paths::data_dir(n)?;
    let show = |p: PathBuf| p.display().to_string();
    let mut v = vec![
        ("BIN", BIN.to_string()),
        ("MODEL_BIN", kudu_brand::MODEL_BIN.to_string()),
        ("DISPLAY_NAME", n.display_name.into()),
        ("APP_BUNDLE", n.app_bundle.into()),
        ("BUNDLE_ID", n.bundle_id.into()),
        ("LAUNCHD_LABEL", n.launchd_label().into()),
        ("KEYCHAIN_SERVICE", n.keychain_service().into()),
        ("SIGNING_IDENTITY", n.signing_identity.into()),
        ("NATIVE_MESSAGING_HOST", n.native_messaging_host().into()),
        ("EXTENSION_ID", n.extension_id.unwrap_or_default().into()),
        ("MCP_SERVER", n.mcp_server.into()),
        ("DATA_DIR", show(data.clone())),
        ("DB", show(data.join(DB_FILE))),
        ("SOCKET", show(data.join(SOCKET_FILE))),
        ("DB_FILE", DB_FILE.into()),
        ("SOCKET_FILE", SOCKET_FILE.into()),
        ("LOCK_FILE", LOCK_FILE.into()),
        ("LOG_FILE", LOG_FILE.into()),
        ("ENV_PREFIX", ENV_PREFIX.into()),
        (
            "TEST_NOTIFICATION_PREFIX",
            kudu_brand::TEST_NOTIFICATION_PREFIX.into(),
        ),
    ];
    if cfg!(target_os = "macos") {
        let home = paths::home()?;
        v.push(("APP", show(paths::app_bundle_in(&home, n.app_bundle))));
        v.push((
            "LAUNCH_AGENT_PLIST",
            show(paths::launch_agent_plist(&home, n.launchd_label())),
        ));
        v.push(("LOG", show(paths::default_log()?)));
    }
    Ok(v)
}

/// `'value'` for a POSIX shell.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn cmd_brand(shell: bool, json: bool, extension_js: bool) -> CliResult<()> {
    if extension_js {
        print!("{}", kudu_brand::extension_brand_js());
        return Ok(());
    }
    let vars = brand_vars()?;
    if shell {
        for (k, v) in &vars {
            println!("BRAND_{k}={}", shell_quote(v));
        }
    } else if json {
        let map: serde_json::Map<String, serde_json::Value> = vars
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.into()))
            .collect();
        println!("{}", serde_json::to_string_pretty(&map)?);
    } else {
        for (k, v) in &vars {
            println!("{k:<26} {v}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kudu_core::time::FixedOffset;
    use std::collections::BTreeMap;

    fn at(tz: &dyn TimeZone, date: &str, hour: Ms, min: Ms) -> Ms {
        local_midnight(tz, Date::parse(date).unwrap()) + hour * HOUR_MS + min * 60_000
    }

    /// Ahmad's first night: work on the 14th from 20:00, past midnight, the report at 01:54
    /// on the 15th. `last` is the 14th, though the 15th already has activity.
    #[test]
    fn last_day_after_midnight_is_the_evening_just_worked() {
        let tz = FixedOffset::minutes(120);
        let now = at(&tz, "2026-10-15", 1, 54);
        let (latest, from, to) = last_day_window(&tz, now);
        assert_eq!(latest.to_string(), "2026-10-14");
        assert_eq!(to, at(&tz, "2026-10-15", 0, 0));
        assert_eq!(from, at(&tz, "2026-10-01", 0, 0), "two weeks back");
        let active: BTreeMap<String, Ms> = [
            ("2026-10-14".to_string(), 90 * 60_000),
            ("2026-10-15".to_string(), 69 * 60_000),
        ]
        .into();
        assert_eq!(pick_last_day(latest, &active).to_string(), "2026-10-14");
        // From 05:00 the 15th is the day.
        let (latest, _, _) = last_day_window(&tz, at(&tz, "2026-10-15", 5, 0));
        assert_eq!(pick_last_day(latest, &active).to_string(), "2026-10-15");
    }

    #[test]
    fn last_day_passes_over_days_without_activity() {
        let latest = Date::parse("2026-10-19").unwrap(); // a Monday morning, nothing yet
        let active: BTreeMap<String, Ms> = [
            ("2026-10-16".to_string(), 3_600_000),
            ("2026-10-17".to_string(), 0),
        ]
        .into();
        assert_eq!(pick_last_day(latest, &active).to_string(), "2026-10-16");
        assert_eq!(
            pick_last_day(latest, &BTreeMap::new()).to_string(),
            "2026-10-19",
            "no activity at all: the latest day"
        );
    }
}
