//! `kudu-budget`: drives realistic load into the core and measures what it costs.
//!
//! The parent process spawns itself as a child that runs only the core (a `Recorder` on an
//! encrypted store) fed the way the daemon will feed it: one window heartbeat a second, about
//! ten app switches a minute, browser tab events while a browser is in front, a flush a
//! second. The parent samples the child from outside once a second, so the sampler's own cost
//! is not counted. The first seconds (process start, opening the store) are reported apart.
//!
//!     kudu-budget [--duration SECS] [--flush-every SECS] [--json FILE] [--seed N]

mod attach;

use kudu_capture::*;
use kudu_core::key::{Key, MemoryKeyProvider};
use kudu_core::recorder::Recorder;
use kudu_core::store::{database_files, Store};
use serde::Serialize;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Targets for the core's share of the always-on budget.
const TARGET_CPU_PERCENT: f64 = 0.5;
const TARGET_RSS_MB: f64 = 40.0;
/// Seconds the child runs before measurement starts (process start, opening the store).
const WARMUP_SECS: u64 = 3;
/// The OS reports CPU time in whole milliseconds, so CPU percentiles are taken over windows
/// of this many seconds (a resolution of 0.02% of a core) rather than single seconds.
pub(crate) const CPU_WINDOW_SECS: usize = 5;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let duration: u64 = flag("--duration")
        .map(|d| d.parse().expect("--duration takes seconds"))
        .unwrap_or(120);
    let seed: u64 = flag("--seed")
        .map(|s| s.parse().expect("--seed takes a number"))
        .unwrap_or(7);
    let flush_every: u64 = flag("--flush-every")
        .map(|s| s.parse().expect("--flush-every takes seconds"))
        .unwrap_or(1)
        .max(1);
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "kudu-budget [--duration SECS (120)] [--flush-every SECS (1)] [--json FILE] [--seed N]"
        );
        println!(
            "kudu-budget --pid PID [--duration SECS (120)] [--interval SECS (1)] [--socket PATH] [--json FILE] [--label TEXT]"
        );
        return;
    }
    if args.iter().any(|a| a == "--pid") {
        std::process::exit(attach::run(&args));
    }
    if args.iter().any(|a| a == "--child") {
        let dir = PathBuf::from(flag("--dir").expect("--dir"));
        child(&dir, WARMUP_SECS + duration + 1, seed, flush_every);
        return;
    }
    let report = parent(duration, seed, flush_every);
    print_report(&report);
    if let Some(path) = flag("--json") {
        std::fs::write(&path, serde_json::to_string_pretty(&report).unwrap())
            .expect("write --json");
    }
    if !report.pass {
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------------------
// The child: the core under load.

struct AppSpec {
    id: &'static str,
    name: &'static str,
    /// (title, path, url)
    docs: &'static [(&'static str, Option<&'static str>, Option<&'static str>)],
    weight: u64,
}

const CHROME: &str = "com.google.Chrome";

const APPS: &[AppSpec] = &[
    AppSpec {
        id: CHROME,
        name: "Google Chrome",
        docs: &[
            (
                "Q4 plan - Google Docs",
                None,
                Some("https://docs.google.com/document/d/1AbCdEf/edit?tab=t.0"),
            ),
            (
                "Inbox (4) - maya.k@example.com - Gmail",
                None,
                Some("https://mail.google.com/mail/u/0/#inbox"),
            ),
            (
                "Fix flaky test by maya · Pull Request #412 · acme/sidequest",
                None,
                Some("https://github.com/acme/sidequest/pull/412"),
            ),
            ("ChatGPT", None, Some("https://chatgpt.com/c/68f0a1b2-77aa")),
            (
                "Course: Distributed Systems",
                None,
                Some("https://moodle.example-uni.edu/course/view.php?id=4411"),
            ),
            (
                "Chase Online - Accounts",
                None,
                Some("https://secure.chase.com/web/auth/dashboard"),
            ),
        ],
        weight: 6,
    },
    AppSpec {
        id: "com.microsoft.VSCode",
        name: "Code",
        docs: &[
            (
                "main.rs — sidequest",
                Some("/Users/maya/code/sidequest/src/main.rs"),
                None,
            ),
            (
                "store.rs — sidequest",
                Some("/Users/maya/code/sidequest/src/store.rs"),
                None,
            ),
            (
                "README.md — sidequest",
                Some("/Users/maya/code/sidequest/README.md"),
                None,
            ),
        ],
        weight: 5,
    },
    AppSpec {
        id: "com.tinyspeck.slackmacgap",
        name: "Slack",
        docs: &[
            ("#team-planning - Acme - Slack", None, None),
            ("DM with Sam - Acme - Slack", None, None),
        ],
        weight: 4,
    },
    AppSpec {
        id: "com.microsoft.Word",
        name: "Microsoft Word",
        docs: &[
            (
                "Thesis draft.docx",
                Some("/Users/maya/Uni/Thesis draft.docx"),
                None,
            ),
            (
                "Receipt 4111 1111 1111 1111.docx",
                Some("/Users/maya/Documents/Receipt 4111 1111 1111 1111.docx"),
                None,
            ),
        ],
        weight: 3,
    },
    AppSpec {
        id: "notion.id",
        name: "Notion",
        docs: &[("Sprint notes", None, None)],
        weight: 2,
    },
    AppSpec {
        id: "us.zoom.xos",
        name: "zoom.us",
        docs: &[("Zoom Meeting", None, None)],
        weight: 2,
    },
    AppSpec {
        id: "com.apple.Terminal",
        name: "Terminal",
        docs: &[("maya — zsh — 120×40", None, None)],
        weight: 2,
    },
    AppSpec {
        id: "com.1password.1password",
        name: "1Password",
        docs: &[("Vault — Personal", None, None)],
        weight: 1,
    },
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn now_ms() -> Ms {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as Ms
}

#[derive(Serialize, Default)]
struct ChildStats {
    open_ms: u128,
    seconds: u64,
    heartbeats: u64,
    app_switches: u64,
    browser_heartbeats: u64,
    flushes: u64,
    rows_written: u64,
    tick_us_p50: u64,
    tick_us_p95: u64,
    tick_us_max: u64,
    db_bytes: u64,
    pages_written: u64,
    cipher_version: String,
    cipher_memory_security: String,
}

fn child(dir: &Path, secs: u64, seed: u64, flush_every: u64) {
    let host = "budget-host";
    let db = dir.join("budget.db");
    let opened = Instant::now();
    let store = Store::open(&db, &MemoryKeyProvider::with_key(Key::generate().unwrap())).unwrap();
    let mut stats = ChildStats {
        open_ms: opened.elapsed().as_millis(),
        cipher_version: store.cipher_version().unwrap_or_default(),
        cipher_memory_security: store.pragma("cipher_memory_security").unwrap_or_default(),
        ..Default::default()
    };
    let mut rec = Recorder::new(store).unwrap();
    let app_bucket = BucketRef::new(BucketKind::App, "mac-app", host);
    let win_bucket = BucketRef::new(BucketKind::Window, "mac-window", host);
    let afk_bucket = BucketRef::new(BucketKind::Afk, "mac-afk", host);
    let tab_bucket = BucketRef::browser("ext-chrome", host, "com.google.chrome");
    let total_weight: u64 = APPS.iter().map(|a| a.weight).sum();
    let mut rng = Rng(seed);
    let (mut app, mut doc) = (0usize, 0usize);
    let mut tick_us = Vec::with_capacity(secs as usize);
    let start = Instant::now();

    for s in 0..secs {
        let due = start + Duration::from_secs(s);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let work = Instant::now();
        let ts = now_ms();
        // About ten app switches a minute, always to another app; now and then another
        // document in the same app.
        if rng.below(6) == 0 {
            let others = total_weight - APPS[app].weight;
            let mut pick = rng.below(others);
            let next = APPS.iter().enumerate().position(|(i, a)| {
                if i == app {
                    false
                } else if pick < a.weight {
                    true
                } else {
                    pick -= a.weight;
                    false
                }
            });
            app = next.unwrap_or(0);
            stats.app_switches += 1;
            doc = rng.below(APPS[app].docs.len() as u64) as usize;
        } else if rng.below(30) == 0 {
            doc = rng.below(APPS[app].docs.len() as u64) as usize;
        }
        let a = &APPS[app];
        let (title, path, url) = a.docs[doc];
        // Idle for 20 s every 5 minutes, as reading does.
        let idle = s % 300 >= 280;
        let mut signals = vec![
            Heartbeat {
                bucket: app_bucket.clone(),
                ts,
                obs: Observation::App(AppObs {
                    app_id: a.id.into(),
                    app_name: a.name.into(),
                }),
            },
            Heartbeat {
                bucket: win_bucket.clone(),
                ts,
                obs: Observation::Window(WindowObs {
                    app_id: a.id.into(),
                    title: title.into(),
                    path: path.map(Into::into),
                    url: url.map(Into::into),
                    edited: s % 40 < 20,
                    untitled: false,
                    private: false,
                }),
            },
            Heartbeat {
                bucket: afk_bucket.clone(),
                ts,
                obs: Observation::Afk {
                    status: if idle { AfkObs::Idle } else { AfkObs::Active },
                },
            },
        ];
        if a.id == CHROME {
            stats.browser_heartbeats += 1;
            signals.push(Heartbeat {
                bucket: tab_bucket.clone(),
                ts,
                obs: Observation::Browser(BrowserObs {
                    url: url.unwrap_or_default().into(),
                    title: title.into(),
                    private: false,
                    excluded: false,
                }),
            });
        }
        for hb in &signals {
            rec.heartbeat(hb).unwrap();
        }
        stats.heartbeats += signals.len() as u64;
        rec.tick(ts).unwrap();
        if (s + 1) % flush_every == 0 {
            rec.flush().unwrap();
        }
        tick_us.push(work.elapsed().as_micros() as u64);
        stats.seconds += 1;
    }
    stats.pages_written = rec.store().pages_written() as u64;
    stats.flushes = rec.stats.flushes;
    stats.rows_written = rec.stats.rows_written;
    drop(rec);
    stats.db_bytes = database_files(&db)
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok())
        .map(|m| m.len())
        .sum();
    tick_us.sort_unstable();
    stats.tick_us_p50 = percentile(&tick_us, 50);
    stats.tick_us_p95 = percentile(&tick_us, 95);
    stats.tick_us_max = tick_us.last().copied().unwrap_or(0);
    println!("STATS {}", serde_json::to_string(&stats).unwrap());
}

pub(crate) fn percentile<T: Copy + Default>(sorted: &[T], p: usize) -> T {
    if sorted.is_empty() {
        return T::default();
    }
    sorted[((sorted.len() - 1) * p).div_ceil(100)]
}

// ---------------------------------------------------------------------------------------
// The parent: sampling and the report.

#[derive(Serialize)]
struct Report {
    os: String,
    arch: String,
    cpu: String,
    logical_cpus: usize,
    duration_s: u64,
    flush_every_s: u64,
    cpu_avg_percent: f64,
    cpu_avg_percent_of_machine: f64,
    cpu_p50_percent: f64,
    cpu_p95_percent: f64,
    cpu_max_percent: f64,
    rss_p50_mb: f64,
    rss_p95_mb: f64,
    rss_max_mb: f64,
    disk_written_kb_per_min: f64,
    startup_cpu_ms: u64,
    child: serde_json::Value,
    target_cpu_percent: f64,
    target_rss_mb: f64,
    pass: bool,
}

fn parent(duration: u64, seed: u64, flush_every: u64) -> Report {
    let dir =
        std::env::temp_dir().join(format!("{}-{}", env!("CARGO_PKG_NAME"), std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--child", "--dir", dir.to_str().unwrap()])
        .args([
            "--duration",
            &duration.to_string(),
            "--seed",
            &seed.to_string(),
        ])
        .args(["--flush-every", &flush_every.to_string()])
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the load child");
    let pid = Pid::from_u32(child.id());
    let mut sys = System::new();
    let kind = ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_disk_usage();
    let sample = |sys: &mut System| {
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
        sys.process(pid).map(|p| {
            (
                p.accumulated_cpu_time(),
                p.memory(),
                p.disk_usage().total_written_bytes,
            )
        })
    };

    let t0 = Instant::now();
    std::thread::sleep(Duration::from_secs(WARMUP_SECS));
    let (startup_cpu, _, written0) = sample(&mut sys).expect("child exited during warm-up");
    let mut window = (Instant::now(), startup_cpu);
    let mut last = window;
    let mut cpu_pct = Vec::new();
    let mut rss = Vec::new();
    let mut end_cpu = startup_cpu;
    let mut end_written = written0;
    for s in 1..=duration {
        let due = t0 + Duration::from_secs(WARMUP_SECS + s);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        let Some((cpu, mem, written)) = sample(&mut sys) else {
            break;
        };
        let now = Instant::now();
        if (s as usize).is_multiple_of(CPU_WINDOW_SECS) {
            let wall_ms = now.duration_since(window.0).as_secs_f64() * 1000.0;
            cpu_pct.push((cpu - window.1) as f64 / wall_ms * 100.0);
            window = (now, cpu);
        }
        rss.push(mem as f64 / 1_048_576.0);
        last = (now, cpu);
        end_cpu = cpu;
        end_written = written;
    }
    let measured_ms =
        last.0.duration_since(t0).as_secs_f64() * 1000.0 - WARMUP_SECS as f64 * 1000.0;

    let stdout = child.stdout.take().unwrap();
    let mut child_stats = serde_json::Value::Null;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(json) = line.strip_prefix("STATS ") {
            child_stats = serde_json::from_str(json).unwrap_or_default();
        }
    }
    let status = child.wait().unwrap();
    assert!(status.success(), "the load child failed: {status}");
    let _ = std::fs::remove_dir_all(&dir);

    let cpu_avg = (end_cpu - startup_cpu) as f64 / measured_ms * 100.0;
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut sorted_cpu = cpu_pct.clone();
    sorted_cpu.sort_by(f64::total_cmp);
    let mut sorted_rss = rss.clone();
    sorted_rss.sort_by(f64::total_cmp);
    let rss_max = sorted_rss.last().copied().unwrap_or(0.0);
    let pass = cpu_avg < TARGET_CPU_PERCENT && rss_max < TARGET_RSS_MB;
    let mut cpu_sys = System::new();
    cpu_sys.refresh_cpu_all();
    Report {
        os: format!(
            "{} {}",
            System::name().unwrap_or_default(),
            System::os_version().unwrap_or_default()
        ),
        arch: std::env::consts::ARCH.into(),
        cpu: cpu_sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .unwrap_or_default(),
        logical_cpus: logical,
        duration_s: duration,
        flush_every_s: flush_every,
        cpu_avg_percent: cpu_avg,
        cpu_avg_percent_of_machine: cpu_avg / logical as f64,
        cpu_p50_percent: percentile(&sorted_cpu, 50),
        cpu_p95_percent: percentile(&sorted_cpu, 95),
        cpu_max_percent: sorted_cpu.last().copied().unwrap_or(0.0),
        rss_p50_mb: percentile(&sorted_rss, 50),
        rss_p95_mb: percentile(&sorted_rss, 95),
        rss_max_mb: rss_max,
        disk_written_kb_per_min: (end_written - written0) as f64
            / 1024.0
            / (measured_ms / 60_000.0),
        startup_cpu_ms: startup_cpu,
        child: child_stats,
        target_cpu_percent: TARGET_CPU_PERCENT,
        target_rss_mb: TARGET_RSS_MB,
        pass,
    }
}

fn print_report(r: &Report) {
    let c = &r.child;
    println!(
        "kudu-budget: {} s of load on {} {} ({}, {} logical CPUs)",
        r.duration_s, r.os, r.arch, r.cpu, r.logical_cpus
    );
    println!("  cadence   a flush every {} s", r.flush_every_s);
    println!(
        "  load      {} heartbeats ({} browser), {} app switches ({:.1}/min), {} flushes, {} rows written",
        c["heartbeats"], c["browser_heartbeats"], c["app_switches"],
        c["app_switches"].as_f64().unwrap_or(0.0) / (c["seconds"].as_f64().unwrap_or(1.0) / 60.0),
        c["flushes"], c["rows_written"],
    );
    println!(
        "  store     SQLCipher {}, memory security {}, opened in {} ms, {} KB on disk at the end",
        c["cipher_version"].as_str().unwrap_or("?"),
        c["cipher_memory_security"].as_str().unwrap_or("?"),
        c["open_ms"],
        c["db_bytes"].as_u64().unwrap_or(0) / 1024
    );
    println!(
        "  CPU       avg {:.3}% of one core ({:.3}% of the machine); per {} s window p50 {:.3}%, p95 {:.3}%, max {:.3}%   target avg < {}%",
        r.cpu_avg_percent, r.cpu_avg_percent_of_machine, CPU_WINDOW_SECS, r.cpu_p50_percent, r.cpu_p95_percent, r.cpu_max_percent, r.target_cpu_percent
    );
    println!(
        "  memory    RSS p50 {:.1} MB, p95 {:.1} MB, max {:.1} MB   target < {} MB",
        r.rss_p50_mb, r.rss_p95_mb, r.rss_max_mb, r.target_rss_mb
    );
    println!(
        "  work      per second p50 {} µs, p95 {} µs, max {} µs (inside the child, heartbeats + flush)",
        c["tick_us_p50"], c["tick_us_p95"], c["tick_us_max"]
    );
    let seconds = c["seconds"].as_f64().unwrap_or(1.0);
    let pages = c["pages_written"].as_f64().unwrap_or(0.0);
    let kb_per_min = pages * (4096.0 + 24.0) / 1024.0 / (seconds / 60.0);
    println!(
        "  writes    {} pages to the WAL: {:.0} KB a minute (~{:.0} MB a day); OS per-process physical writes: {:.0} KB a minute",
        pages,
        kb_per_min,
        kb_per_min * 60.0 * 24.0 / 1024.0,
        r.disk_written_kb_per_min,
    );
    println!(
        "  startup   {} ms CPU to start and open the store (not in the average)",
        r.startup_cpu_ms
    );
    println!("  verdict   {}", if r.pass { "PASS" } else { "FAIL" });
}
