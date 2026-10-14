//! Planted end-to-end tests on a real Mac: the real `kudu` binary, real apps, a scratch store.
//! All `#[ignore]`; run them with `scripts/e2e-macos.sh` (which builds, checks permissions
//! without prompting, and runs them one at a time). A test that needs a permission this Mac
//! hasn't granted prints `SKIPPED: <why>` and passes.
//!
//! The daemon here is a child of the test, so its Accessibility and Automation rights are those
//! of the terminal app the tests run in; the launchd test uses the Kudu Dev.app bundle.
#![cfg(target_os = "macos")]

use kudu_core::model::EventData;
use kudu_daemon::proto::Request;
use kudu_e2e::{
    contains, every_byte, kudu_bin, mac, now_ms, skip, stored_events, wait_for_socket, ProbeLog,
    Scratch, TestDaemon,
};
use std::process::Command;
use std::time::{Duration, Instant};

const TEXTEDIT: &str = "com.apple.TextEdit";
const FINDER: &str = "com.apple.finder";
const PREVIEW: &str = "com.apple.Preview";
const KEYCHAIN: &str = "com.apple.keychainaccess";
const CHROME: &str = "com.google.Chrome";
const SAFARI: &str = "com.apple.Safari";

/// Puts back whatever was frontmost when the test began.
struct RestoreFront(Option<String>);

impl RestoreFront {
    fn new() -> RestoreFront {
        RestoreFront(mac::frontmost())
    }
}

impl Drop for RestoreFront {
    fn drop(&mut self) {
        if let Some(app) = &self.0 {
            mac::activate(app);
        }
    }
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn app_ms(events: &[kudu_core::model::StoredEvent], app: &str) -> i64 {
    let want = app.to_ascii_lowercase();
    events
        .iter()
        .filter(|e| matches!(&e.event.data, EventData::App { app_id, .. } if *app_id == want))
        .map(|e| e.event.duration())
        .sum()
}

fn osascript(script: &str) -> Result<String, String> {
    let out = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// 1. App switches: each activation lands as an app event with the right bundle id within 2 s.
#[test]
#[ignore]
fn e2e_1_app_switches_land_within_two_seconds() {
    let _front = RestoreFront::new();
    let s = Scratch::new("switch");
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let browser = [CHROME, SAFARI]
        .into_iter()
        .find(|b| !mac::running(b).is_empty());
    let mut apps = vec![TEXTEDIT, FINDER, PREVIEW];
    match browser {
        Some(b) => apps.push(b),
        None => eprintln!("note: no browser is running; the browser step is left out"),
    }
    let mut lat = Vec::new();
    for round in 0..2 {
        for app in &apps {
            if mac::running(app).is_empty() {
                skip!("{app} is not running (start it once, with no document open)");
            }
            let t = Instant::now();
            assert!(mac::activate(app), "activate {app}");
            let got = probe.wait_app(app, t, Duration::from_secs(2));
            lat.push((round, *app, got));
            sleep(1200);
        }
    }
    drop(_front);
    sleep(500);
    d.stop();
    for (round, app, got) in &lat {
        eprintln!("round {round}: {app:<22} {got:?}");
    }
    assert!(
        lat.iter().all(|(_, _, got)| got.is_some()),
        "every switch lands within 2 s: {lat:?}"
    );
    let events = stored_events(&s);
    for app in &apps {
        assert!(app_ms(&events, app) > 0, "{app} stored");
    }
}

/// 2. Document state in TextEdit, and Preview opening a PDF: needs Accessibility (for the
///    daemon) and Automation of TextEdit and Preview (for the test to drive them).
#[test]
#[ignore]
fn e2e_2_document_state_in_textedit_and_preview() {
    if !mac::ax_trusted() {
        skip!("Accessibility is not granted to the app running the tests; window titles and documents can't be read");
    }
    for app in [TEXTEDIT, PREVIEW] {
        if !mac::automation_granted(app) {
            skip!("Automation of {app} is not granted (code {}); the test can't drive it without a prompt", mac::automation(app));
        }
    }
    let _front = RestoreFront::new();
    let s = Scratch::new("doc");
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let saved = s.0.join("e2e saved.txt");
    let te =
        |script: &str| osascript(&format!("tell application \"TextEdit\" to {script}")).unwrap();
    te("activate");
    te("make new document");
    sleep(2500);
    te("set text of front document to \"planted text\"");
    sleep(6000);
    te(&format!(
        "save front document in POSIX file \"{}\"",
        saved.display()
    ));
    sleep(3000);
    te("set text of front document to \"more planted text\"");
    sleep(6000);
    te("close front document saving no");
    sleep(2000);
    // Preview: a PDF fixture opened through LaunchServices.
    let pdf = s.0.join("e2e fixture.pdf");
    std::fs::write(&pdf, MINIMAL_PDF).unwrap();
    Command::new("/usr/bin/open")
        .args(["-a", "Preview"])
        .arg(&pdf)
        .status()
        .unwrap();
    sleep(4000);
    let _ = osascript("tell application \"Preview\" to close front document saving no");
    sleep(1000);
    drop(_front);
    d.stop();
    let windows: Vec<(String, Option<String>, bool, bool)> = stored_events(&s)
        .into_iter()
        .filter_map(|e| match e.event.data {
            EventData::Window {
                app_id,
                doc,
                edited,
                untitled,
                ..
            } if app_id == "com.apple.textedit" || app_id == "com.apple.preview" => {
                Some((app_id, doc, edited, untitled))
            }
            _ => None,
        })
        .collect();
    eprintln!("{windows:#?}");
    let has = |doc: Option<&str>, edited: bool, untitled: bool| {
        windows.iter().any(|w| {
            w.0 == "com.apple.textedit" && w.1.as_deref() == doc && w.2 == edited && w.3 == untitled
        })
    };
    let saved = saved.to_str().unwrap();
    assert!(has(None, false, true), "new document: untitled");
    assert!(has(None, true, true), "typed: edited and untitled");
    assert!(
        has(Some(saved), false, false),
        "saved: its path, not edited"
    );
    assert!(has(Some(saved), true, false), "typed again: edited");
    assert!(
        windows
            .iter()
            .any(|w| w.0 == "com.apple.preview" && w.1.as_deref() == pdf.to_str()),
        "Preview: the PDF's path"
    );
    let _ = probe;
}

/// The smallest PDF Preview opens: one empty page.
const MINIMAL_PDF: &[u8] = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

/// 3. An excluded app (Keychain Access, on the default list) frontmost: no stored event names
///    it, nothing of it is in the file, and its time counts as excluded.
#[test]
#[ignore]
fn e2e_3_excluded_app_keychain_access() {
    let _front = RestoreFront::new();
    let launched = mac::running(KEYCHAIN).is_empty();
    if launched {
        Command::new("/usr/bin/open")
            .args(["-g", "-b", KEYCHAIN])
            .status()
            .unwrap();
        sleep(3000);
    }
    let s = Scratch::new("excl");
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    mac::activate(TEXTEDIT);
    sleep(2000);
    // An app with no window open can take a moment to come forward; ask a few times.
    let mut front = false;
    for _ in 0..5 {
        mac::activate(KEYCHAIN);
        if mac::wait_front(KEYCHAIN, Duration::from_secs(2)) {
            front = true;
            break;
        }
    }
    assert!(
        front,
        "Keychain Access never came to the front (frontmost: {:?})",
        mac::frontmost()
    );
    sleep(6000);
    let st = d.status();
    drop(_front);
    sleep(1500);
    d.stop();
    if launched {
        for pid in mac::running(KEYCHAIN) {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
    let events = stored_events(&s);
    for e in &events {
        let text = serde_json::to_string(&e.event.data)
            .unwrap()
            .to_ascii_lowercase();
        assert!(
            !text.contains("keychain"),
            "an event names Keychain Access: {text}"
        );
    }
    let excluded: i64 = events
        .iter()
        .filter(|e| e.event.data == EventData::Excluded)
        .map(|e| e.event.duration())
        .max()
        .unwrap_or(0);
    assert!(excluded >= 5000, "excluded time is recorded: {excluded} ms");
    for (name, bytes) in every_byte(&s) {
        for p in ["keychainaccess", "Keychain Access", "keychain access"] {
            assert!(!contains(&bytes, p), "{p:?} found in {name}");
        }
    }
    let shown = probe.all_json().to_ascii_lowercase();
    assert!(!shown.contains("keychain"), "the probe named it: {shown}");
    if st.accessibility == Some(true) {
        let not_read = st.watcher.as_ref().unwrap()["windows_not_read"]
            .as_u64()
            .unwrap();
        assert!(not_read >= 1, "its window was never read");
    } else {
        eprintln!("note: Accessibility not granted, so no window was read at all; the app-level exclusion is what this run proves");
    }
}

/// 4. Browsers fail closed: a page whose title is a planted string, in a separate Chrome
///    instance (its own profile, closed afterwards, so the user's Chrome is untouched). The
///    title and URL are never stored; the time lands under Chrome.
#[test]
#[ignore]
fn e2e_4_browser_page_title_never_lands() {
    let chrome_app = std::path::Path::new("/Applications/Google Chrome.app");
    if !chrome_app.exists() {
        skip!("Google Chrome is not installed");
    }
    let _front = RestoreFront::new();
    let s = Scratch::new("browser");
    let planted = format!("PLANTED-PAGE-{}", now_ms() % 1_000_000);
    let page = s.0.join(format!("{planted}-path.html"));
    std::fs::write(
        &page,
        format!("<!doctype html><title>{planted} statement</title><h1>{planted}</h1>"),
    )
    .unwrap();
    let profile = s.0.join("chrome-profile");
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let before = mac::running(CHROME);
    Command::new("/usr/bin/open")
        .args(["-g", "-n", "-a"])
        .arg(chrome_app)
        .arg("--args")
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
        ])
        .arg(format!("file://{}", page.display()))
        .status()
        .unwrap();
    // The new instance: a Chrome pid that wasn't there before.
    let deadline = Instant::now() + Duration::from_secs(20);
    let pid = loop {
        if let Some(p) = mac::running(CHROME)
            .into_iter()
            .find(|p| !before.contains(p))
        {
            break p;
        }
        assert!(Instant::now() < deadline, "the test Chrome didn't start");
        sleep(200);
    };
    sleep(3000);
    mac::activate_pid(pid);
    sleep(6000);
    let st = d.status();
    drop(_front);
    sleep(1000);
    unsafe { libc::kill(pid, libc::SIGTERM) };
    d.stop();
    let events = stored_events(&s);
    assert!(app_ms(&events, CHROME) >= 4000, "Chrome's time is recorded");
    for e in &events {
        if let EventData::Window {
            app_id, title, doc, ..
        } = &e.event.data
        {
            if app_id == "com.google.chrome" {
                assert!(
                    title.is_empty() && doc.is_none(),
                    "a Chrome window kept its page"
                );
            }
        }
    }
    for (name, bytes) in every_byte(&s) {
        assert!(
            !contains(&bytes, &planted),
            "the planted title or URL is in {name}"
        );
    }
    assert!(!probe.all_json().contains(&planted));
    eprintln!(
        "accessibility {:?}; windows never read (browsers, excluded): {}",
        st.accessibility,
        st.watcher.as_ref().unwrap()["windows_not_read"]
    );
    // Wait for the test Chrome to go before its profile is removed.
    let deadline = Instant::now() + Duration::from_secs(10);
    while mac::running(CHROME).contains(&pid) && Instant::now() < deadline {
        sleep(200);
    }
}

/// 5. Redaction live: a document whose file name holds an email address and a card-like
///    number lands redacted. Needs Accessibility and Automation of TextEdit.
#[test]
#[ignore]
fn e2e_5_redaction_live() {
    if !mac::ax_trusted() {
        skip!("Accessibility is not granted to the app running the tests");
    }
    if !mac::automation_granted(TEXTEDIT) {
        skip!(
            "Automation of TextEdit is not granted (code {})",
            mac::automation(TEXTEDIT)
        );
    }
    let _front = RestoreFront::new();
    let s = Scratch::new("redact");
    let name = "report jane.doe.e2e@example.com 4111 1111 1111 1111.txt";
    let file = s.0.join(name);
    std::fs::write(&file, "planted").unwrap();
    let d = TestDaemon::start(&s);
    Command::new("/usr/bin/open")
        .args(["-a", "TextEdit"])
        .arg(&file)
        .status()
        .unwrap();
    sleep(5000);
    osascript("tell application \"TextEdit\" to close front document saving no").unwrap();
    sleep(1000);
    drop(_front);
    d.stop();
    let docs: Vec<String> = stored_events(&s)
        .into_iter()
        .filter_map(|e| match e.event.data {
            EventData::Window { doc: Some(d), .. } => Some(d),
            _ => None,
        })
        .collect();
    let want = s.0.join("report [email] [number].txt");
    assert!(docs.iter().any(|d| d == want.to_str().unwrap()), "{docs:?}");
    for (where_, bytes) in every_byte(&s) {
        for p in ["jane.doe.e2e@example.com", "4111 1111 1111 1111"] {
            assert!(!contains(&bytes, p), "{p:?} in {where_}");
        }
    }
}

fn post(name: &str) {
    use objc2_foundation::{NSDistributedNotificationCenter, NSString};
    unsafe {
        NSDistributedNotificationCenter::defaultCenter()
            .postNotificationName_object_userInfo_deliverImmediately(
                &NSString::from_str(name),
                None,
                None,
                true,
            );
    }
}

/// 6. Lock and unlock, injected: nothing is recorded while "locked", recording resumes after.
///    (The real screen is never locked: the daemon also observes test-only lock names, through
///    the same handler, and the test posts those. Sleep and wake are injected through the
///    watcher's handlers in the in-process test, `capture-macos/tests/appkit_live.rs`.)
#[test]
#[ignore]
fn e2e_6_nothing_recorded_while_locked() {
    let _front = RestoreFront::new();
    let s = Scratch::new("lock");
    let d = TestDaemon::start(&s);
    mac::activate(TEXTEDIT);
    sleep(3000);
    post(kudu_brand::TEST_SCREEN_LOCKED);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !d.status().locked {
        assert!(Instant::now() < deadline, "the daemon didn't see the lock");
        sleep(100);
    }
    let locked_at = now_ms();
    for app in [FINDER, PREVIEW, FINDER, PREVIEW] {
        mac::activate(app);
        sleep(1500);
    }
    let unlock_at = now_ms();
    post(kudu_brand::TEST_SCREEN_UNLOCKED);
    let deadline = Instant::now() + Duration::from_secs(3);
    while d.status().locked {
        assert!(
            Instant::now() < deadline,
            "the daemon didn't see the unlock"
        );
        sleep(100);
    }
    mac::activate(TEXTEDIT);
    sleep(3000);
    drop(_front);
    d.stop();
    let events = stored_events(&s);
    let mut locked_event = None;
    for e in &events {
        match e.event.data {
            EventData::Locked => locked_event = Some((e.event.start, e.event.end)),
            EventData::App { .. } | EventData::Window { .. } | EventData::Afk { .. } => {
                // Nothing may cover an instant well inside the lock.
                let inside = e.event.start < unlock_at - 1000 && e.event.end > locked_at + 1000;
                assert!(!inside, "recorded while locked: {:?}", e.event);
            }
            _ => {}
        }
    }
    let (ls, le) = locked_event.expect("a locked interval");
    assert!(
        ls <= locked_at + 500 && le >= unlock_at - 500,
        "locked {ls}..{le}"
    );
    assert!(
        events.iter().any(|e| e.event.start >= unlock_at - 500
            && matches!(&e.event.data, EventData::App { app_id, .. } if app_id == "com.apple.textedit")),
        "recording resumed after the unlock"
    );
}

/// 7. Crash and restart: `kill -9` the daemon under launchd. It is restarted, the store passes
///    its integrity checks, and at most 5 s (one flush interval, plus a tick) is lost.
#[test]
#[ignore]
fn e2e_7_kill_9_under_launchd() {
    let Some(bundle) = std::env::var_os(kudu_brand::env_var("E2E_BUNDLE")) else {
        skip!(
            "{} is not set (scripts/e2e-macos.sh builds the bundle)",
            kudu_brand::env_var("E2E_BUNDLE")
        );
    };
    let bin = kudu_daemon::paths::bundle_binary(std::path::Path::new(&bundle));
    let label = format!("{}.e2e", kudu_brand::ACTIVE.launchd_label());
    let _front = RestoreFront::new();
    let s = Scratch::new("crash");
    let common = |cmd: &mut Command| {
        cmd.arg("--db")
            .arg(s.db())
            .arg("--dev-key-file")
            .arg(s.key_file());
    };
    let mut install = Command::new(&bin);
    common(&mut install);
    install
        .args(["install", "--label", label.as_str(), "--log"])
        .arg(s.0.join(kudu_brand::LOG_FILE));
    let out = install.output().unwrap();
    assert!(
        out.status.success(),
        "install: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let paths = s.paths();
    let uninstall = || {
        let _ = Command::new(&bin)
            .args(["uninstall", "--label", label.as_str()])
            .output();
    };
    let status = || -> kudu_daemon::proto::StatusReport {
        let mut c = kudu_daemon::client::Client::connect(&paths)
            .unwrap()
            .unwrap();
        serde_json::from_value(c.request(&Request::Status).unwrap().data.unwrap()).unwrap()
    };
    let pid1 = status().pid;
    for app in [TEXTEDIT, FINDER, PREVIEW, FINDER, TEXTEDIT, PREVIEW, FINDER] {
        mac::activate(app);
        sleep(1100);
    }
    // Somewhere inside a flush interval.
    sleep((now_ms() % 4000) as u64);
    let kill_at = now_ms();
    unsafe { libc::kill(pid1 as i32, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(30);
    let pid2 = loop {
        sleep(250);
        if let Ok(Some(mut c)) = kudu_daemon::client::Client::connect(&paths) {
            if let Ok(r) = c.request(&Request::Status) {
                let st: kudu_daemon::proto::StatusReport =
                    serde_json::from_value(r.data.unwrap()).unwrap();
                if st.pid != pid1 {
                    break st.pid;
                }
            }
        }
        if Instant::now() > deadline {
            uninstall();
            panic!("launchd did not restart the daemon within 30 s");
        }
    };
    let restarted_after = now_ms() - kill_at;
    mac::activate(TEXTEDIT);
    sleep(2500);
    uninstall();
    drop(_front);
    wait_gone(&paths);
    let store = kudu_core::store::Store::open_with_key(&s.db(), &s.key()).unwrap();
    store.integrity_check().expect("integrity after kill -9");
    let events = stored_events(&s);
    let last_before = events
        .iter()
        .filter(|e| e.event.end <= kill_at)
        .map(|e| e.event.end)
        .max()
        .unwrap();
    let lost = kill_at - last_before;
    eprintln!("pid {pid1} killed, pid {pid2} restarted {restarted_after} ms later; lost {lost} ms");
    assert!(
        lost <= 6_500,
        "lost {lost} ms (a 5 s flush interval plus a tick)"
    );
    assert!(
        events.iter().any(|e| e.event.start > kill_at),
        "recording went on after the restart"
    );
}

fn wait_gone(paths: &kudu_daemon::paths::Paths) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while kudu_daemon::client::Client::connect(paths)
        .ok()
        .flatten()
        .is_some()
        && Instant::now() < deadline
    {
        sleep(200);
    }
}

/// 8. IPC through the real binary: private permissions, and a pause through the socket (the
///    `kudu pause` command) records nothing. (Another user's connection is refused: that rule
///    is unit-tested on the peer check, since this Mac has no second user to try it with.)
#[test]
#[ignore]
fn e2e_8_socket_permissions_and_pause() {
    use std::os::unix::fs::PermissionsExt;
    let _front = RestoreFront::new();
    let s = Scratch::new("ipc");
    let d = TestDaemon::start(&s);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&d.paths.dir), 0o700, "data directory");
    assert_eq!(mode(&d.paths.socket), 0o600, "socket");
    let cli = |args: &[&str]| {
        let out = Command::new(kudu_bin())
            .arg("--db")
            .arg(s.db())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    mac::activate(TEXTEDIT);
    sleep(2000);
    assert!(cli(&["pause"]).contains("paused"));
    let paused_at = now_ms();
    for app in [FINDER, PREVIEW, FINDER] {
        mac::activate(app);
        sleep(1500);
    }
    let resumed_at = now_ms();
    assert!(cli(&["resume"]).contains("resumed"));
    mac::activate(PREVIEW);
    sleep(2500);
    let status = cli(&["status"]);
    assert!(status.contains("daemon: running"), "{status}");
    drop(_front);
    d.stop();
    for f in [
        kudu_brand::DB_FILE.to_string(),
        format!("{}-wal", kudu_brand::DB_FILE),
    ] {
        let p = s.db().with_file_name(&f);
        if p.exists() {
            assert_eq!(mode(&p), 0o600, "{f}");
        }
    }
    let events = stored_events(&s);
    for e in &events {
        if matches!(
            e.event.data,
            EventData::App { .. } | EventData::Window { .. } | EventData::Afk { .. }
        ) {
            let inside = e.event.start < resumed_at - 500 && e.event.end > paused_at + 500;
            assert!(!inside, "recorded while paused: {:?}", e.event);
        }
    }
    assert!(app_ms(&events, PREVIEW) > 0, "recording resumed");
    let _ = wait_for_socket;
}
