//! `solo`: a dev CLI. Ingest a synthetic persona week, inspect its metrics and timeline,
//! compare against the fixture's answer key, and exercise the store's delete/export/wipe/
//! pause/retention operations. See the README's "Run the CLI on a fixture" section.

mod compare;
mod render;
mod zone;

use clap::{Parser, Subcommand};
use solo_core::key::{DevFileKeyProvider, KeyProvider, KeychainKeyProvider};
use solo_core::metrics::{self, MetricsConfig};
use solo_core::recorder::{self, Recorder};
use solo_core::store::Store;
use solo_core::time::{
    local, local_midnight, Date, FixedOffset, TimeZone, WorkingHours, HOUR_MS, MINUTE_MS,
};
use solo_core::Ms;
use solo_fixtures::{week, PersonaId, Settings, Week, DEFAULT_SEED};
use std::error::Error;
use std::path::PathBuf;
use zone::{now_ms, LocalZone};

type CliResult<T> = Result<T, Box<dyn Error>>;

const SETTING_UTC_OFFSET_MIN: &str = "utc_offset_min";
const SETTING_METRICS_CONFIG: &str = "metrics_config";

#[derive(Parser)]
#[command(
    name = "solo",
    version,
    about = "solo dev CLI: ingest a fixture, inspect metrics and the timeline, manage the store"
)]
struct Cli {
    /// Path to the encrypted database. Default: the OS data directory.
    #[arg(long, env = "SOLO_DB", global = true)]
    db: Option<PathBuf>,
    /// A plain-hex key file to use instead of the OS key store. Development only.
    #[arg(long, env = "SOLO_DEV_KEY_FILE", global = true)]
    dev_key_file: Option<PathBuf>,
    /// The host to report on. Default: the most recently active host in the store.
    #[arg(long, global = true)]
    host: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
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
        /// One local day, YYYY-MM-DD.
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
    /// Print the store's status.
    Status,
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
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> CliResult<()> {
    let cli = Cli::parse();
    match &cli.command {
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
        Command::Status => cmd_status(&cli),
        Command::Exclude { app, domain } => cmd_exclude(&cli, app.clone(), domain.clone()),
        Command::Retention { days, off } => cmd_retention(&cli, *days, *off),
        Command::Prune => cmd_prune(&cli),
    }
}

// ---------------------------------------------------------------------------------------
// Shared setup: the database path, the key provider, the store, the host and the time zone.

fn default_db_path() -> CliResult<PathBuf> {
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").map_err(|_| "HOME is not set")?;
        Ok(PathBuf::from(home).join("Library/Application Support/solo/solo.db"))
    } else if cfg!(target_os = "windows") {
        let appdata = std::env::var("APPDATA").map_err(|_| "APPDATA is not set")?;
        Ok(PathBuf::from(appdata).join("solo").join("solo.db"))
    } else if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        Ok(PathBuf::from(xdg).join("solo").join("solo.db"))
    } else {
        let home = std::env::var("HOME").map_err(|_| "HOME is not set")?;
        Ok(PathBuf::from(home).join(".local/share/solo/solo.db"))
    }
}

fn db_path(cli: &Cli) -> CliResult<PathBuf> {
    match &cli.db {
        Some(p) => Ok(p.clone()),
        None => default_db_path(),
    }
}

/// The key provider for this run. Prints the dev-key-file warning once, here, since every
/// command calls this exactly once.
fn key_provider(cli: &Cli) -> Box<dyn KeyProvider> {
    match &cli.dev_key_file {
        Some(path) => {
            eprintln!("using a dev key file; never for real data");
            Box::new(DevFileKeyProvider::new(path.clone()))
        }
        None => Box::new(KeychainKeyProvider::new("default")),
    }
}

fn open_store(cli: &Cli) -> CliResult<Store> {
    let path = db_path(cli)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let keys = key_provider(cli);
    Ok(Store::open(&path, keys.as_ref())?)
}

fn resolve_host(cli: &Cli, store: &Store) -> CliResult<String> {
    if let Some(h) = &cli.host {
        return Ok(h.clone());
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
// Subcommands.

fn cmd_ingest(cli: &Cli, persona: &str, seed: Option<u64>) -> CliResult<()> {
    let persona_id = parse_persona(persona)?;
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let w: Week = week(persona_id, seed);
    let store = open_store(cli)?;
    let mut rec = Recorder::new(store)?;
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
            solo_fixtures::write_jsonl(&w, &mut f)?;
        }
        None => {
            let mut stdout = std::io::stdout();
            solo_fixtures::write_jsonl(&w, &mut stdout)?;
        }
    }
    Ok(())
}

/// Returns whether the week matched its key (every field printed `ok`).
fn cmd_key(cli: &Cli, persona: &str, seed: Option<u64>) -> CliResult<bool> {
    let persona_id = parse_persona(persona)?;
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let w = week(persona_id, seed);
    let store = open_store(cli)?;
    let tz = FixedOffset::minutes(w.settings.tz_offset_min);
    let cfg = metrics_config_from(&w.settings);
    let m = metrics::compute(&store, &w.host, w.from_ms, w.to_ms, &cfg, &tz)?;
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

fn cmd_metrics(
    cli: &Cli,
    day: Option<String>,
    from: Option<String>,
    to: Option<String>,
    week: bool,
    json: bool,
) -> CliResult<()> {
    let store = open_store(cli)?;
    let host = resolve_host(cli, &store)?;
    let (tz, cfg) = tz_and_config(&store)?;

    let (from_ms, to_ms) = if let Some(d) = day {
        let date = Date::parse(&d).ok_or_else(|| format!("invalid --day {d:?}"))?;
        zone::day_range(tz.as_ref(), date)
    } else if from.is_some() || to.is_some() {
        let f = from.ok_or("--from requires --to")?;
        let t = to.ok_or("--to requires --from")?;
        let fd = Date::parse(&f).ok_or_else(|| format!("invalid --from {f:?}"))?;
        let td = Date::parse(&t).ok_or_else(|| format!("invalid --to {t:?}"))?;
        (
            local_midnight(tz.as_ref(), fd),
            local_midnight(tz.as_ref(), td.succ()),
        )
    } else {
        let _ = week; // `--week` and no flags mean the same thing.
        zone::week_range(&store, tz.as_ref())?
    };

    let m = metrics::compute(&store, &host, from_ms, to_ms, &cfg, tz.as_ref())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&m)?);
    } else {
        render::print_metrics(&m, tz.as_ref());
    }
    Ok(())
}

fn cmd_timeline(cli: &Cli, day: Option<String>, json: bool) -> CliResult<()> {
    let store = open_store(cli)?;
    let host = resolve_host(cli, &store)?;
    let (tz, _cfg) = tz_and_config(&store)?;

    let date = match day {
        Some(d) => Date::parse(&d).ok_or_else(|| format!("invalid --day {d:?}"))?,
        None => zone::default_day(&store, tz.as_ref())?,
    };
    let (from, to) = zone::day_range(tz.as_ref(), date);
    let segs = metrics::timeline(&store, &host, from, to)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&segs)?);
    } else {
        render::print_timeline(&segs, tz.as_ref());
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
    let store = open_store(cli)?;
    let mut rec = Recorder::new(store)?;
    let (tz, _cfg) = tz_and_config(rec.store())?;
    let now = now_ms();

    let (from_ms, to_ms) = if last_hour {
        (now - HOUR_MS, now)
    } else if today {
        zone::day_range(tz.as_ref(), local(tz.as_ref(), now).date)
    } else {
        let f = from.ok_or("--from requires --to")?;
        let t = to.ok_or("--to requires --from")?;
        (
            zone::parse_datetime(tz.as_ref(), &f)?,
            zone::parse_datetime(tz.as_ref(), &t)?,
        )
    };

    let report = rec.delete_range(from_ms, to_ms, now)?;
    println!("deleted: {}", report.deleted);
    println!("trimmed: {}", report.trimmed);
    println!("split: {}", report.split);
    Ok(())
}

fn cmd_export(cli: &Cli, out: Option<PathBuf>) -> CliResult<()> {
    let store = open_store(cli)?;
    let count = match out {
        Some(path) => {
            let mut f = std::fs::File::create(&path)?;
            store.export_json(&mut f)?
        }
        None => {
            let mut stdout = std::io::stdout();
            store.export_json(&mut stdout)?
        }
    };
    eprintln!("events: {count}");
    Ok(())
}

fn cmd_wipe(cli: &Cli, yes: bool) -> CliResult<()> {
    if !yes {
        return Err("refusing to wipe without --yes (nothing was changed)".into());
    }
    let path = db_path(cli)?;
    let keys = key_provider(cli);
    let existed: Vec<_> = solo_core::store::database_files(&path)
        .into_iter()
        .filter(|f| f.exists())
        .collect();
    solo_core::store::wipe(&path, keys.as_ref())?;
    if existed.is_empty() {
        println!("no database files existed at {}", path.display());
    } else {
        for f in &existed {
            println!("removed {}", f.display());
        }
    }
    println!("removed the key from {}", keys.describe());
    Ok(())
}

fn cmd_pause(cli: &Cli, minutes: Option<u64>) -> CliResult<()> {
    let store = open_store(cli)?;
    let mut rec = Recorder::new(store)?;
    let now = now_ms();
    let until = minutes.map(|m| now + m as Ms * MINUTE_MS);
    rec.pause(now, until)?;
    match minutes {
        Some(m) => println!("paused for {m} minutes"),
        None => println!("paused"),
    }
    Ok(())
}

fn cmd_resume(cli: &Cli) -> CliResult<()> {
    let store = open_store(cli)?;
    let mut rec = Recorder::new(store)?;
    rec.resume(now_ms())?;
    println!("resumed");
    Ok(())
}

fn cmd_status(cli: &Cli) -> CliResult<()> {
    let path = db_path(cli)?;
    let keys = key_provider(cli);
    let exists = std::fs::metadata(&path)
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    println!("db: {}", path.display());
    println!("key store: {}", keys.describe());
    println!("exists: {exists}");
    if !exists {
        return Ok(());
    }

    let store = Store::open(&path, keys.as_ref())?;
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

    let paused: Option<recorder::PauseState> = store.setting(recorder::SETTING_PAUSE)?;
    match paused {
        Some(p) => println!(
            "paused: yes (since {}{})",
            p.since_ms,
            p.until_ms
                .map(|u| format!(", until {u}"))
                .unwrap_or_default()
        ),
        None => println!("paused: no"),
    }
    let retention: Option<u32> = store.setting(recorder::SETTING_RETENTION_DAYS)?;
    println!(
        "retention days: {}",
        retention
            .map(|d| d.to_string())
            .unwrap_or_else(|| "unlimited".to_string())
    );
    let excluded_apps: Vec<String> = store
        .setting(recorder::SETTING_EXCLUDED_APPS)?
        .unwrap_or_default();
    let excluded_domains: Vec<String> = store
        .setting(recorder::SETTING_EXCLUDED_DOMAINS)?
        .unwrap_or_default();
    println!(
        "excluded apps: {}",
        if excluded_apps.is_empty() {
            "-".to_string()
        } else {
            excluded_apps.join(", ")
        }
    );
    println!(
        "excluded domains: {}",
        if excluded_domains.is_empty() {
            "-".to_string()
        } else {
            excluded_domains.join(", ")
        }
    );
    Ok(())
}

fn cmd_exclude(cli: &Cli, app: Option<String>, domain: Option<String>) -> CliResult<()> {
    if app.is_none() && domain.is_none() {
        return Err("exclude needs --app or --domain".into());
    }
    let store = open_store(cli)?;
    let mut rec = Recorder::new(store)?;
    let mut apps: Vec<String> = rec
        .store()
        .setting(recorder::SETTING_EXCLUDED_APPS)?
        .unwrap_or_default();
    let mut domains: Vec<String> = rec
        .store()
        .setting(recorder::SETTING_EXCLUDED_DOMAINS)?
        .unwrap_or_default();
    if let Some(a) = app {
        if !apps.contains(&a) {
            apps.push(a);
        }
    }
    if let Some(d) = domain {
        if !domains.contains(&d) {
            domains.push(d);
        }
    }
    rec.set_user_exclusions(&apps, &domains, now_ms())?;
    println!("excluded apps: {}", apps.join(", "));
    println!("excluded domains: {}", domains.join(", "));
    Ok(())
}

fn cmd_retention(cli: &Cli, days: Option<u32>, off: bool) -> CliResult<()> {
    if days.is_some() == off {
        return Err("retention needs exactly one of --days N or --off".into());
    }
    let store = open_store(cli)?;
    let mut rec = Recorder::new(store)?;
    rec.set_retention_days(days)?;
    match days {
        Some(d) => println!("retention: {d} days"),
        None => println!("retention: off"),
    }
    Ok(())
}

fn cmd_prune(cli: &Cli) -> CliResult<()> {
    let store = open_store(cli)?;
    let mut rec = Recorder::new(store)?;
    match rec.apply_retention(now_ms())? {
        Some(report) => println!(
            "deleted: {} trimmed: {} split: {}",
            report.deleted, report.trimmed, report.split
        ),
        None => println!("no retention period set"),
    }
    Ok(())
}
