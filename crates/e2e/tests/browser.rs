//! The browser extension, end to end (I4): Chrome for Testing (headless, a temporary profile,
//! the extension loaded unpacked) → the native-messaging host (the real `kudu` binary) → a test
//! daemon on a scratch store. Every test is ignored; `scripts/e2e-browser-macos.sh` runs them.
//! They never touch the user's Chrome, profile or daemon, and never take the focus.
#![cfg(target_os = "macos")]

use kudu_core::capture::BucketKind;
use kudu_core::metrics;
use kudu_core::model::EventData;
use kudu_core::segments::State;
use kudu_core::store::Store;
use kudu_daemon::proto::ProbeEvent;
use kudu_e2e::browser::*;
use kudu_e2e::{contains, every_byte, ProbeLog, Scratch};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One browser at a time: the tests share the machine's CPU and the DevTools port range.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

macro_rules! need_chrome {
    () => {
        if chrome().is_none() {
            println!("SKIPPED: no Chrome for Testing (scripts/e2e-browser-macos.sh downloads it)");
            return;
        }
    };
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// The browser bucket's events, read from the store (the daemon must be stopped).
fn browser_events(s: &Scratch) -> Vec<(i64, i64, EventData)> {
    let store = Store::open_with_key(&s.db(), &s.key()).unwrap();
    let ids: Vec<i64> = store
        .buckets(Some(HOST))
        .unwrap()
        .into_iter()
        .filter(|b| b.kind == BucketKind::Browser)
        .map(|b| {
            assert_eq!(
                b.app.as_deref(),
                Some(CFT),
                "the browser is named by the OS"
            );
            b.id
        })
        .collect();
    store
        .events(HOST, 0, i64::MAX / 2)
        .unwrap()
        .into_iter()
        .filter(|e| ids.contains(&e.bucket_id))
        .map(|e| (e.event.start, e.event.end, e.event.data))
        .collect()
}

/// Waits for the extension's first report (it sends the tab in front when it starts).
fn wait_first_report(d: &Daemon) {
    assert!(
        wait_for(Duration::from_secs(20), || d
            .status()
            .browsers
            .iter()
            .any(|b| b.reports > 0)),
        "the extension never reported: {:?}",
        d.status().browsers
    );
}

/// The first browser event after `since` with this title, and how long after `since` it came.
fn landed(
    probe: &ProbeLog,
    since: Instant,
    title: &str,
    limit: Duration,
) -> Option<(Duration, ProbeEvent)> {
    let deadline = Instant::now() + limit;
    loop {
        for (at, ev) in probe.events.lock().unwrap().iter() {
            if *at < since || ev.kind != "browser" {
                continue;
            }
            if let Some(EventData::Browser { title: t, .. }) = &ev.data {
                if t == title {
                    return Some((at.duration_since(since), ev.clone()));
                }
            }
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 1. Three pages with planted titles, switched between: each lands in the browser bucket
///    within 2 s, with its domain and title.
#[test]
#[ignore = "drives Chrome for Testing"]
fn e2e_browser_1_tab_switches_land_within_2_s() {
    need_chrome!();
    let _one = lock();
    let web = Web::start();
    let pages = [
        (
            "http://alpha.planted.test/one",
            "/one",
            "PLANTED-ONE tab",
            "alpha.planted.test",
        ),
        (
            "http://beta.planted.test/two",
            "/two",
            "PLANTED-TWO tab",
            "beta.planted.test",
        ),
        (
            "http://gamma.planted.test/three",
            "/three",
            "PLANTED-THREE tab",
            "gamma.planted.test",
        ),
    ];
    for (_, path, title, _) in pages {
        web.page(path, title);
    }
    let mut d = Daemon::start("br1");
    let b = Browser::launch(Launch {
        daemon: &d,
        web: &web,
        extension: true,
    });
    let mut cdp = b.cdp();
    wait_first_report(&d);
    let probe = ProbeLog::start(&d.s.paths());
    let mut targets = Vec::new();
    for (url, _, title, _) in pages {
        let since = Instant::now();
        targets.push(cdp.open(url));
        let (after, _) = landed(&probe, since, title, Duration::from_secs(5))
            .unwrap_or_else(|| panic!("{title} never landed: {}", probe.all_json()));
        println!("opened {title}: landed after {after:?}");
    }
    let mut worst = Duration::ZERO;
    for i in [0usize, 1, 2, 0, 2, 1] {
        std::thread::sleep(Duration::from_millis(1500));
        let (_, _, title, domain) = pages[i];
        let since = Instant::now();
        cdp.activate(&targets[i]);
        let (after, ev) = landed(&probe, since, title, Duration::from_secs(2))
            .unwrap_or_else(|| panic!("{title} didn't land within 2 s: {}", probe.all_json()));
        match ev.data {
            Some(EventData::Browser {
                domain: Some(dm), ..
            }) => assert_eq!(dm, domain),
            other => panic!("{other:?}"),
        }
        worst = worst.max(after);
        println!("switched to {title}: landed after {after:?}");
    }
    println!("slowest switch: {worst:?}");
    assert_eq!(d.status().browsers[0].refused, 0);
    drop(cdp);
    drop(b);
    d.stop();
    let events = browser_events(&d.s);
    for (url, _, title, domain) in pages {
        assert!(
            events.iter().any(|(_, _, e)| *e
                == EventData::Browser {
                    url: url.into(),
                    domain: Some(domain.into()),
                    title: title.into(),
                }),
            "{title} stored with its URL and domain: {events:?}"
        );
    }
    for (name, bytes) in every_byte(&d.s) {
        assert!(
            !contains(&bytes, "PLANTED-WINDOW-TITLE"),
            "a browser's window title was kept, in {name}"
        );
    }
}

/// 2. An incognito window with a planted title, the extension allowed in incognito: never
///    stored. The extension sends only "private"; the database, the WAL and the raw file bytes
///    hold nothing of it.
#[test]
#[ignore = "drives Chrome for Testing"]
fn e2e_browser_2_private_windows_never_land() {
    need_chrome!();
    let _one = lock();
    let web = Web::start();
    web.page("/before", "PLANTED-BEFORE tab");
    web.page("/private", "PLANTED-PRIVATE-TITLE");
    let mut d = Daemon::start("br2");
    let b = Browser::launch(Launch {
        daemon: &d,
        web: &web,
        extension: true,
    });
    let mut cdp = b.cdp();
    wait_first_report(&d);
    let page = cdp.extensions_page();
    cdp.allow_incognito(&page);
    let info = cdp
        .eval(
            &page,
            &format!(
                "chrome.developerPrivate.getExtensionInfo('{}').then(i => i.incognitoAccess)",
                extension_id()
            ),
        )
        .unwrap();
    assert_eq!(info["isActive"], true, "allowed in incognito: {info}");
    // A normal tab first, so the daemon has a page to go on with if the private window leaked.
    cdp.open("http://alpha.planted.test/before");
    std::thread::sleep(Duration::from_secs(3));
    let reports_before = d.status().browsers[0].reports;
    // The incognito window, opened from the extension's own worker (DevTools can't open the
    // real incognito profile).
    let sw = cdp
        .service_worker(Duration::from_secs(15))
        .expect("the extension restarts after the incognito change");
    let s = cdp.attach(&sw);
    cdp.eval(
        &s,
        "chrome.windows.create({ incognito: true, url: 'http://secret.planted.test/private' }).then(w => w.incognito)",
    )
    .unwrap();
    let start = kudu_e2e::now_ms();
    std::thread::sleep(Duration::from_secs(5));
    let st = d.status();
    assert!(
        st.browsers[0].reports > reports_before,
        "the extension reported the private window (as private): {:?}",
        st.browsers
    );
    assert_eq!(
        st.browsers[0].refused, 0,
        "nothing came that had to be refused"
    );
    let errors = cdp.extension_errors(&page);
    drop(cdp);
    drop(b);
    d.stop();
    assert_eq!(errors["runtime"], serde_json::json!([]), "{errors}");
    let events = browser_events(&d.s);
    let private: Vec<_> = events.iter().filter(|(s, _, _)| *s >= start).collect();
    assert!(!private.is_empty(), "{events:?}");
    assert!(
        private.iter().all(|(_, _, e)| *e == EventData::Excluded),
        "the private window's time is excluded, nothing else: {private:?}"
    );
    for (name, bytes) in every_byte(&d.s) {
        for p in ["PLANTED-PRIVATE-TITLE", "secret.planted.test"] {
            assert!(!contains(&bytes, p), "{p:?} found in {name}");
        }
    }
}

/// 3. A page on a default-excluded banking domain (served here under that name): its time is
///    excluded, with no detail, and its title is nowhere in the file. The extension dropped it
///    itself (the daemon refused nothing).
#[test]
#[ignore = "drives Chrome for Testing"]
fn e2e_browser_3_excluded_domains_never_land() {
    need_chrome!();
    let _one = lock();
    let web = Web::start();
    web.page("/statement", "PLANTED-BANK-TITLE");
    let mut d = Daemon::start("br3");
    let b = Browser::launch(Launch {
        daemon: &d,
        web: &web,
        extension: true,
    });
    let mut cdp = b.cdp();
    wait_first_report(&d);
    let start = kudu_e2e::now_ms();
    cdp.open("http://secure.chase.com/statement");
    std::thread::sleep(Duration::from_secs(5));
    let st = d.status();
    assert_eq!(
        st.browsers[0].refused, 0,
        "the extension dropped it before sending"
    );
    drop(cdp);
    drop(b);
    d.stop();
    let store = Store::open_with_key(&d.s.db(), &d.s.key()).unwrap();
    let m = metrics::compute(
        &store,
        HOST,
        start,
        kudu_e2e::now_ms(),
        &Default::default(),
        &kudu_core::time::FixedOffset::UTC,
    )
    .unwrap();
    assert!(
        m.excluded_ms >= 3_000,
        "excluded time counted: {}",
        m.excluded_ms
    );
    assert!(m.per_domain_ms.is_empty(), "{:?}", m.per_domain_ms);
    drop(store);
    for (name, bytes) in every_byte(&d.s) {
        for p in ["PLANTED-BANK-TITLE", "chase"] {
            assert!(!contains(&bytes, p), "{p:?} found in {name}");
        }
    }
}

/// 4. A URL with a query token, a fragment and `user:pass@` is stored without them.
#[test]
#[ignore = "drives Chrome for Testing"]
fn e2e_browser_4_urls_lose_their_query_fragment_and_user_info() {
    need_chrome!();
    let _one = lock();
    let web = Web::start();
    web.page("/norm", "PLANTED-NORM tab");
    let mut d = Daemon::start("br4");
    let b = Browser::launch(Launch {
        daemon: &d,
        web: &web,
        extension: true,
    });
    let mut cdp = b.cdp();
    wait_first_report(&d);
    cdp.open("http://someone:hunter2@alpha.planted.test/norm?token=PLANTED-TOKEN#PLANTED-FRAGMENT");
    std::thread::sleep(Duration::from_secs(4));
    drop(cdp);
    drop(b);
    d.stop();
    let events = browser_events(&d.s);
    let norm: Vec<_> = events
        .iter()
        .filter_map(|(_, _, e)| match e {
            EventData::Browser { url, title, .. } if title == "PLANTED-NORM tab" => Some(url),
            _ => None,
        })
        .collect();
    assert!(!norm.is_empty(), "{events:?}");
    for url in norm {
        assert_eq!(url, "http://alpha.planted.test/norm");
    }
    for (name, bytes) in every_byte(&d.s) {
        for p in ["hunter2", "someone", "PLANTED-TOKEN", "PLANTED-FRAGMENT"] {
            assert!(!contains(&bytes, p), "{p:?} found in {name}");
        }
    }
}

/// 5. The daemon stops: the extension stays quiet (a few attempts, backing off, no errors in
///    the console), then reaches the daemon again once it is back.
#[test]
#[ignore = "drives Chrome for Testing"]
fn e2e_browser_5_quiet_while_the_daemon_is_off_then_back() {
    need_chrome!();
    let _one = lock();
    let web = Web::start();
    web.page("/one", "PLANTED-ONE tab");
    web.page("/two", "PLANTED-TWO tab");
    let mut d = Daemon::start("br5");
    let b = Browser::launch(Launch {
        daemon: &d,
        web: &web,
        extension: true,
    });
    let mut cdp = b.cdp();
    wait_first_report(&d);
    let one = cdp.open("http://alpha.planted.test/one");
    let two = cdp.open("http://beta.planted.test/two");
    std::thread::sleep(Duration::from_secs(2));
    let before = cdp.extension_state();
    d.stop();
    // 30 s of tab switches every 2.5 s with nobody listening: 12 events.
    let started = Instant::now();
    for i in 0..12 {
        cdp.activate(if i % 2 == 0 { &one } else { &two });
        std::thread::sleep(Duration::from_millis(2500));
    }
    let off = cdp.extension_state();
    let tried = off["attempts"].as_u64().unwrap() - before["attempts"].as_u64().unwrap();
    println!(
        "daemon off for {:?}: 12 tab switches, {tried} attempts, {} failures in a row",
        started.elapsed(),
        off["failures"]
    );
    assert!(tried >= 1, "it tried at least once: {off}");
    assert!(
        tried <= 4,
        "it backed off (5 s, 10 s, 20 s …), no retry storm: {tried} {off}"
    );
    let page = cdp.extensions_page();
    let errors = cdp.extension_errors(&page);
    assert_eq!(
        errors["runtime"],
        serde_json::json!([]),
        "no errors: {errors}"
    );
    assert_eq!(errors["manifest"], serde_json::json!([]), "{errors}");
    // Back: the next tab switch after the back-off lands.
    d.restart();
    let probe = ProbeLog::start(&d.s.paths());
    let retry_at = off["retryAt"].as_i64().unwrap_or(0);
    let wait = (retry_at - kudu_e2e::now_ms()).max(0) as u64;
    std::thread::sleep(Duration::from_millis(wait + 200));
    let since = Instant::now();
    cdp.activate(&one);
    let (after, _) = landed(&probe, since, "PLANTED-ONE tab", Duration::from_secs(2))
        .unwrap_or_else(|| panic!("no report once the daemon was back: {}", probe.all_json()));
    println!("daemon back: the next switch after the back-off landed after {after:?} (waited {wait} ms for the back-off)");
    let back = cdp.extension_state();
    assert_eq!(back["failures"], 0, "{back}");
}

/// 6. The join: with the extension, the browser's window time shows the page's domain and
///    title; without it, the same time stays "page hidden".
#[test]
#[ignore = "drives Chrome for Testing"]
fn e2e_browser_6_the_join_shows_the_page_and_without_it_the_page_stays_hidden() {
    need_chrome!();
    let _one = lock();
    let web = Web::start();
    web.page("/one", "PLANTED-ONE tab");
    web.page("/two", "PLANTED-TWO tab");
    let mut d = Daemon::start("br6");
    // Without the extension.
    let a0 = kudu_e2e::now_ms();
    {
        let b = Browser::launch(Launch {
            daemon: &d,
            web: &web,
            extension: false,
        });
        let mut cdp = b.cdp();
        cdp.open("http://alpha.planted.test/one");
        std::thread::sleep(Duration::from_secs(6));
    }
    let a1 = kudu_e2e::now_ms();
    // With it.
    let b = Browser::launch(Launch {
        daemon: &d,
        web: &web,
        extension: true,
    });
    let mut cdp = b.cdp();
    wait_first_report(&d);
    let b0 = kudu_e2e::now_ms();
    cdp.open("http://beta.planted.test/two");
    std::thread::sleep(Duration::from_secs(6));
    let b1 = kudu_e2e::now_ms();
    drop(cdp);
    drop(b);
    d.stop();
    let store = Store::open_with_key(&d.s.db(), &d.s.key()).unwrap();
    let segs = metrics::timeline(&store, HOST, a0, b1).unwrap();
    // The browser's active time within [from, to): each segment clipped to it.
    let browser_time = |from: i64, to: i64| {
        segs.iter()
            .filter(|s| s.state == State::Active && s.app.as_deref() == Some(CFT))
            .filter(|s| s.start < to && s.end > from)
            .map(|s| {
                let mut c = s.clone();
                c.start = c.start.max(from);
                c.end = c.end.min(to);
                c
            })
            .collect::<Vec<_>>()
    };
    let without = browser_time(a0, a1);
    assert!(
        without.iter().map(|s| s.duration()).sum::<i64>() >= 4_000,
        "{without:?}"
    );
    for s in &without {
        assert_eq!(s.domain, None, "hidden: {s:?}");
        assert_eq!(s.doc, None, "hidden: {s:?}");
        assert!(
            s.title.as_deref().is_none_or(str::is_empty),
            "hidden: {s:?}"
        );
    }
    let with = browser_time(b0, b1);
    let shown: i64 = with
        .iter()
        .filter(|s| {
            s.domain.as_deref() == Some("beta.planted.test")
                && s.title.as_deref() == Some("PLANTED-TWO tab")
                && s.doc.as_deref() == Some("http://beta.planted.test/two")
        })
        .map(|s| s.duration())
        .sum();
    assert!(
        shown >= 4_000,
        "the page's time shows its domain and title: {with:?}"
    );
    println!(
        "without the extension: {} ms hidden; with it: {shown} ms shown",
        without.iter().map(|s| s.duration()).sum::<i64>()
    );
}

// ---------------------------------------------------------------------------------------------
// 8. The budget: a real daemon process measured from outside, Chrome for Testing with (or
//    without, as the control) the extension, a tab switch every 10 s and a title change every
//    30 s. `scripts/e2e-browser-macos.sh --budget MINUTES` runs it both ways.

/// One process of the test browser, as `ps` sees it.
#[derive(Clone, Debug)]
struct Proc {
    pid: u32,
    rss_kb: u64,
    cpu_s: f64,
    role: String,
}

/// `ps` CPU time, `[[dd-]hh:]mm:ss.cc`, in seconds.
fn ps_time(t: &str) -> f64 {
    let (days, rest) = match t.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().unwrap_or(0.0), r),
        None => (0.0, t),
    };
    let parts: Vec<f64> = rest.split(':').map(|p| p.parse().unwrap_or(0.0)).collect();
    let s = parts.iter().fold(0.0, |acc, p| acc * 60.0 + p);
    days * 86_400.0 + s
}

/// Every process of the browser using `profile`, with its role (the extension's own process is
/// a renderer started with `--extension-process`).
fn browser_procs(profile: &std::path::Path) -> Vec<Proc> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-axww", "-o", "pid=,rss=,time=,command="])
        .output()
        .unwrap();
    let marker = format!("--user-data-dir={}", profile.display());
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(&marker))
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let pid = f.next()?.parse().ok()?;
            let rss_kb = f.next()?.parse().ok()?;
            let cpu_s = ps_time(f.next()?);
            let role = if l.contains("--extension-process") {
                "extension"
            } else if let Some(i) = l.find("--type=") {
                l[i + 7..].split_whitespace().next().unwrap_or("helper")
            } else {
                "browser"
            };
            Some(Proc {
                pid,
                rss_kb,
                cpu_s,
                role: role.to_string(),
            })
        })
        .collect()
}

#[test]
#[ignore = "a long budget run (scripts/e2e-browser-macos.sh --budget)"]
fn browser_budget() {
    need_chrome!();
    let _one = lock();
    let env = |k: &str| std::env::var(kudu_brand::env_var(k)).ok();
    let minutes: u64 = env("E2E_BUDGET_MINUTES")
        .and_then(|m| m.parse().ok())
        .unwrap_or(30);
    let extension = env("E2E_BUDGET_EXTENSION").as_deref() != Some("0");
    let out_dir = std::path::PathBuf::from(
        env("E2E_BUDGET_OUT").unwrap_or_else(|| "target/budget-browser".into()),
    );
    std::fs::create_dir_all(&out_dir).unwrap();
    let tag = if extension { "with" } else { "without" };
    let secs = minutes * 60;

    // The real daemon, as a process: its own watcher, its own tick; the browser counts as in
    // front for the extension's tab (a headless browser never is).
    let s = Scratch::new(&format!("bud{tag}"));
    let log = std::fs::File::create(s.0.join(kudu_brand::LOG_FILE)).unwrap();
    let mut daemon = std::process::Command::new(kudu_e2e::kudu_bin())
        .arg("--db")
        .arg(s.db())
        .arg("--dev-key-file")
        .arg(s.key_file())
        .args(["daemon", "--test-frontmost", CFT])
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    kudu_e2e::wait_for_socket(&s.paths(), Duration::from_secs(20));

    let web = Web::start();
    let pages = ["/a", "/b", "/c", "/d"];
    for (i, p) in pages.iter().enumerate() {
        web.page(p, &format!("PLANTED budget page {i}"));
    }
    let profile = s.0.join("chrome-profile");
    let b = Browser::launch_for(&s.db(), &profile, &web, extension);
    let mut cdp = b.cdp();
    let mut tabs = Vec::new();
    for (i, p) in pages.iter().enumerate() {
        tabs.push(cdp.open(&format!("http://site{i}.planted.test{p}")));
    }
    std::thread::sleep(Duration::from_secs(5));

    // The daemon, measured from outside for the whole run.
    let budget_bin = kudu_e2e::kudu_bin().with_file_name("kudu-budget");
    let budget_json = out_dir.join(format!("daemon-{tag}.json"));
    let budget = std::process::Command::new(&budget_bin)
        .args([
            "--pid",
            &daemon.id().to_string(),
            "--duration",
            &secs.to_string(),
        ])
        .arg("--socket")
        .arg(&s.paths().socket)
        .arg("--json")
        .arg(&budget_json)
        .args(["--label", &format!("browser budget, extension {tag}")])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("kudu-budget (cargo build --release -p kudu-budget)");

    let first = browser_procs(&profile);
    let mut seen: std::collections::HashMap<u32, (Proc, f64)> = first
        .iter()
        .map(|p| (p.pid, (p.clone(), p.cpu_s)))
        .collect();
    let mut ext_rss: Vec<u64> = Vec::new();
    let start = Instant::now();
    let (mut switches, mut retitles) = (0u64, 0u64);
    let mut i = 0usize;
    while start.elapsed() < Duration::from_secs(secs) {
        std::thread::sleep(Duration::from_secs(10));
        i += 1;
        let t = &tabs[i % tabs.len()];
        cdp.activate(t);
        switches += 1;
        if i.is_multiple_of(3) {
            // A title change on the tab in front, as a chat app's or a doc's.
            let session = cdp.attach(t);
            let _ = cdp.eval(
                &session,
                &format!("document.title = 'PLANTED budget title {i}'"),
            );
            let _ = cdp.call(
                "Target.detachFromTarget",
                serde_json::json!({ "sessionId": session }),
                None,
            );
            retitles += 1;
        }
        for p in browser_procs(&profile) {
            if p.role == "extension" {
                ext_rss.push(p.rss_kb);
            }
            seen.entry(p.pid)
                .and_modify(|e| e.0 = p.clone())
                .or_insert((p.clone(), 0.0));
        }
    }
    let wall = start.elapsed().as_secs_f64();
    let report = String::from_utf8_lossy(&budget.wait_with_output().unwrap().stdout).to_string();
    let st: kudu_daemon::proto::StatusReport = {
        let mut c = kudu_daemon::client::Client::connect(&s.paths())
            .unwrap()
            .unwrap();
        serde_json::from_value(
            c.request(&kudu_daemon::proto::Request::Status)
                .unwrap()
                .data
                .unwrap(),
        )
        .unwrap()
    };
    let mut by_role: std::collections::BTreeMap<String, f64> = Default::default();
    for (p, cpu0) in seen.values() {
        *by_role.entry(p.role.clone()).or_default() += p.cpu_s - cpu0;
    }
    let total: f64 = by_role.values().sum();
    let pct = |cpu: f64| 100.0 * cpu / wall;
    let ext_cpu = by_role.get("extension").copied().unwrap_or(0.0);
    let summary = serde_json::json!({
        "extension": extension,
        "minutes": minutes,
        "wall_s": wall,
        "tab_switches": switches,
        "title_changes": retitles,
        "chrome_cpu_s": total,
        "chrome_cpu_pct_of_one_core": pct(total),
        "chrome_cpu_s_by_role": by_role,
        "extension_process_cpu_s": ext_cpu,
        "extension_process_cpu_pct_of_one_core": pct(ext_cpu),
        "extension_process_rss_kb_max": ext_rss.iter().max(),
        "extension_process_rss_kb_avg": if ext_rss.is_empty() { 0 } else { ext_rss.iter().sum::<u64>() / ext_rss.len() as u64 },
        "daemon_browser_reports": st.browsers.first().map(|b| b.reports),
        "daemon_browser_refused": st.browsers.first().map(|b| b.refused),
    });
    std::fs::write(
        out_dir.join(format!("chrome-{tag}.json")),
        serde_json::to_string_pretty(&summary).unwrap(),
    )
    .unwrap();
    println!("{report}");
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    drop(cdp);
    drop(b);
    // SIGTERM: the daemon flushes and exits.
    unsafe { libc::kill(daemon.id() as i32, libc::SIGTERM) };
    let _ = daemon.wait();
    if extension {
        assert!(
            st.browsers
                .first()
                .is_some_and(|b| b.reports >= switches / 2 && b.refused == 0),
            "{:?}",
            st.browsers
        );
    }
}
