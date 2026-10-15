//! Planted end-to-end tests on a real Windows PC: the real `kudu` binary, real apps, a scratch
//! store with a dev key (never Credential Manager, except the install test's own test entry).
//! All `#[ignore]`; `scripts/e2e-windows.ps1` builds and runs them one at a time.
//!
//! The laptop they run on belongs to someone else:
//! - a UI test starts only after 10 minutes without input and stops if input arrives
//!   (`ui::Guard`);
//! - it closes only the windows it opened, and Office documents without saving, quitting only
//!   the Office instances it started; an app the owner has open is skipped, never touched;
//! - browsers run with a fresh profile in the test's scratch folder;
//! - Windows 11 Notepad is never started: it restores its previous session's tabs (the owner's)
//!   at launch. A stand-in (the test app under Notepad's name, with Notepad's captions) proves the
//!   watcher's path; Notepad's own captions are in docs/WINDOWS_SIGNALS.md as not verified live.
#![cfg(windows)]

use kudu_core::model::EventData;
use kudu_daemon::proto::{Request, StatusReport};
use kudu_e2e::ui::{self, Guard, RestoreFront};
use kudu_e2e::{
    app_ms, contains, every_byte, kill_tree, kudu_bin, now_ms, skip, sleep, stored_events,
    wait_for_socket, wait_gone, ProbeLog, Ps, Scratch, TestDaemon, TestWindow,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const NOTEPAD: &str = "notepad.exe";
const EXPLORER: &str = "explorer.exe";
const WORD: &str = "winword.exe";
const EXCEL: &str = "excel.exe";
const POWERPOINT: &str = "powerpnt.exe";
const EDGE: &str = "msedge.exe";
const CHROME: &str = "chrome.exe";

fn running(exe: &str) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {exe}"), "/NH"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .to_ascii_lowercase()
        .contains(exe)
}

fn program_files(rel: &str) -> Option<PathBuf> {
    ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|d| PathBuf::from(d).join(rel))
        .find(|p| p.exists())
}

fn edge_exe() -> Option<PathBuf> {
    program_files(r"Microsoft\Edge\Application\msedge.exe")
}

fn chrome_exe() -> Option<PathBuf> {
    program_files(r"Google\Chrome\Application\chrome.exe")
}

/// A browser with a fresh profile in the scratch folder, on a local page. Closed (its whole
/// process tree) when dropped.
struct TestBrowser {
    child: std::process::Child,
    pid: u32,
    pub hwnd: isize,
}

impl TestBrowser {
    fn start(exe: &Path, profile: &Path, page: &Path, extra: &[&str]) -> TestBrowser {
        let child = Command::new(exe)
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--new-window",
            ])
            .args(extra)
            .arg(page)
            .spawn()
            .expect("the test browser");
        let pid = child.id();
        let hwnd = ui::wait_for(Duration::from_secs(30), || {
            ui::windows_of(pid)
                .into_iter()
                .find(|h| !ui::caption(*h).is_empty())
        })
        .expect("the test browser's window");
        TestBrowser { child, pid, hwnd }
    }
}

impl Drop for TestBrowser {
    fn drop(&mut self) {
        kill_tree(self.pid);
        let _ = self.child.wait();
        sleep(1500);
    }
}

/// An Office app started by the test through COM, with one new document. Its documents close
/// without saving and the instance quits when dropped.
struct OfficeApp {
    ps: Ps,
    app: &'static str,
    hwnd: isize,
}

impl OfficeApp {
    /// `None` when the app isn't installed, or the owner has it open (never touched then).
    fn start(app: &'static str) -> Option<OfficeApp> {
        let (exe, progid, new_doc, hwnd_expr) = match app {
            WORD => (
                WORD,
                "Word.Application",
                "$doc = $app.Documents.Add()",
                "$app.ActiveWindow.Hwnd",
            ),
            EXCEL => (
                EXCEL,
                "Excel.Application",
                "$doc = $app.Workbooks.Add()",
                "$app.Hwnd",
            ),
            POWERPOINT => (
                POWERPOINT,
                "PowerPoint.Application",
                "$doc = $app.Presentations.Add(-1)",
                "$app.HWND",
            ),
            _ => unreachable!(),
        };
        if running(exe) {
            eprintln!("{app} is already open (the owner's): not touched");
            return None;
        }
        let mut ps = Ps::start();
        if let Err(e) = ps.run(&format!("$app = New-Object -ComObject {progid}")) {
            eprintln!("{app}: {e}");
            return None;
        }
        // From here the instance is the test's: any failure drops `me`, which quits it.
        let mut me = OfficeApp { ps, app, hwnd: 0 };
        let visible = if app == POWERPOINT { "-1" } else { "$true" };
        let steps = [format!("$app.Visible = {visible}"), new_doc.to_string()];
        for step in &steps {
            if let Err(e) = me.ps.run(step) {
                eprintln!("{app}: {step}: {e}");
                return None;
            }
        }
        sleep(1500);
        match me.ps.run(hwnd_expr).map(|h| h.trim().parse::<isize>()) {
            Ok(Ok(h)) => me.hwnd = h,
            other => {
                eprintln!("{app}: no window handle: {other:?}");
                return None;
            }
        }
        Some(me)
    }

    fn run(&mut self, line: &str) -> String {
        self.ps
            .run(line)
            .unwrap_or_else(|e| panic!("{}: {line}: {e}", self.app))
    }

    fn type_into(&mut self) {
        match self.app {
            WORD => self.run("$doc.Content.InsertAfter('typed by the e2e test')"),
            EXCEL => {
                self.run("$doc.Worksheets.Item(1).Range('A1').Value2 = 'typed by the e2e test'")
            }
            _ => self.run("$null = $doc.Slides.Add($doc.Slides.Count + 1, 12)"),
        };
    }

    fn save_as(&mut self, path: &Path) {
        let p = path.display().to_string().replace('\'', "''");
        match self.app {
            WORD => self.run(&format!("$doc.SaveAs2([ref]'{p}')")),
            _ => self.run(&format!("$doc.SaveAs('{p}')")),
        };
    }
}

impl Drop for OfficeApp {
    fn drop(&mut self) {
        let close = match self.app {
            WORD => "foreach ($d in @($app.Documents)) { $d.Close([ref]0) }; $app.Quit([ref]0)",
            EXCEL => "foreach ($d in @($app.Workbooks)) { $d.Close($false) }; $app.Quit()",
            _ => "foreach ($d in @($app.Presentations)) { $d.Saved = -1; $d.Close() }; $app.Quit()",
        };
        let _ = self.ps.run(close);
        let _ = self
            .ps
            .run("[void][Runtime.InteropServices.Marshal]::ReleaseComObject($app); Remove-Variable app, doc; [GC]::Collect(); [GC]::WaitForPendingFinalizers(); [GC]::Collect()");
        // Wait for the instance this test started to go. The app wasn't running when the test
        // began (else it was skipped), so any instance left is the test's own: if Quit didn't
        // end it (a dialog nobody can answer), end it.
        let deadline = Instant::now() + Duration::from_secs(15);
        while running(self.app) && Instant::now() < deadline {
            sleep(300);
        }
        for pid in kudu_e2e::pids_of(self.app) {
            eprintln!("{}: the test's instance didn't quit; ending it", self.app);
            kill_tree(pid);
        }
    }
}

/// An Explorer window on a folder the test made: found by its caption (the folder's name, then
/// " - File Explorer" on Windows 11), closed with `WM_CLOSE`.
struct ExplorerWindow {
    hwnd: isize,
}

impl ExplorerWindow {
    fn open(dir: &Path) -> Option<ExplorerWindow> {
        let name = dir.file_name()?.to_string_lossy().to_string();
        Command::new("explorer.exe").arg(dir).spawn().ok()?;
        let hwnd = ui::wait_for(Duration::from_secs(15), || {
            ui::windows_titled(|t| {
                t == name || t.strip_prefix(&name).is_some_and(|r| r.starts_with(" - "))
            })
            .into_iter()
            .next()
        })?;
        Some(ExplorerWindow { hwnd })
    }
}

impl Drop for ExplorerWindow {
    fn drop(&mut self) {
        ui::close(self.hwnd);
        sleep(500);
    }
}

fn window_events(events: &[kudu_core::model::StoredEvent], app: &str) -> Vec<EventData> {
    events
        .iter()
        .filter(|e| matches!(&e.event.data, EventData::Window { app_id, .. } if app_id == app))
        .map(|e| e.event.data.clone())
        .collect()
}

/// 1. App switches: the test brings a Notepad stand-in, an Explorer window, Word and Edge (each
///    its own, started by the test) to the front in turn, twice. Each lands as an app event with
///    the right executable within 2 s.
#[test]
#[ignore]
fn e2e_1_app_switches_land_within_two_seconds() {
    let Some(guard) = Guard::new() else { return };
    let _front = RestoreFront::new();
    let s = Scratch::new("switch");
    let folder = s.0.join(format!("e2e-folder-{}", now_ms() % 100_000));
    std::fs::create_dir_all(&folder).unwrap();
    let page = s.0.join("page.html");
    std::fs::write(&page, "<!doctype html><title>e2e page</title><h1>e2e</h1>").unwrap();
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let notepad = TestWindow::start(&s.0, NOTEPAD, &["--editor", "Notepad"]);
    let explorer = ExplorerWindow::open(&folder);
    assert!(
        explorer.is_some(),
        "the test's Explorer window was never found"
    );
    let word = OfficeApp::start(WORD);
    let edge = edge_exe().map(|e| TestBrowser::start(&e, &s.0.join("edge"), &page, &[]));
    let mut apps: Vec<(&str, isize)> = vec![(NOTEPAD, notepad.hwnd)];
    if let Some(x) = &explorer {
        apps.push((EXPLORER, x.hwnd));
    }
    if let Some(w) = &word {
        apps.push((WORD, w.hwnd));
    }
    if let Some(b) = &edge {
        apps.push((EDGE, b.hwnd));
    }
    let mut latencies = Vec::new();
    for round in 0..2 {
        for (app, hwnd) in &apps {
            guard.check();
            let since = Instant::now();
            assert!(ui::activate(*hwnd), "{app} never came to the front");
            let lat = probe
                .wait_app(app, since, Duration::from_secs(2))
                .unwrap_or_else(|| panic!("{app} (round {round}) did not land within 2 s"));
            latencies.push((app.to_string(), lat.as_millis()));
            sleep(1500);
        }
    }
    drop(edge);
    drop(word);
    drop(explorer);
    notepad.close();
    drop(_front);
    d.stop();
    let events = stored_events(&s);
    for (app, _) in &apps {
        assert!(app_ms(&events, app) > 0, "{app} stored");
    }
    eprintln!("latencies (ms): {latencies:?}");
}

/// The state of an app's window, waited for after `since` in the probe.
fn expect_window(
    probe: &ProbeLog,
    since: Instant,
    app: &str,
    what: &str,
    f: impl Fn(Option<&str>, bool, bool) -> bool,
) -> String {
    let got = probe.wait_window(since, Duration::from_secs(10), |d| match d {
        EventData::Window {
            app_id,
            doc,
            edited,
            untitled,
            ..
        } => app_id == app && f(doc.as_deref(), *edited, *untitled),
        _ => false,
    });
    match got {
        Some(EventData::Window {
            doc,
            edited,
            untitled,
            ..
        }) => format!(
            "{app} {what}: doc {}, edited {edited}, untitled {untitled}",
            if doc.is_some() {
                "the saved path"
            } else {
                "none"
            }
        ),
        _ => panic!("{app} {what}: never seen; probe: {}", probe.all_json()),
    }
}

/// 2. Document state: new → untitled; typed → edited; saved to a temp path → that path, not
///    edited; typed again → edited; closed without saving. In Word, Excel and PowerPoint (Office
///    through COM), and in the Notepad stand-in (captions only).
#[test]
#[ignore]
fn e2e_2_document_state() {
    let Some(guard) = Guard::new() else { return };
    let _front = RestoreFront::new();
    let s = Scratch::new("docs");
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let mut results = Vec::new();

    // The Notepad stand-in: Notepad's own captions, typed into for real. A new window usually
    // comes to the front by itself, so its first event can precede `activate`: wait from before
    // it started.
    let t = Instant::now();
    let mut np = TestWindow::start(&s.0, NOTEPAD, &["--editor", "Notepad"]);
    assert!(ui::activate(np.hwnd));
    results.push(expect_window(&probe, t, NOTEPAD, "new", |doc, e, u| {
        doc.is_none() && !e && u
    }));
    guard.check();
    ui::type_text(np.hwnd, "typed by the e2e test");
    results.push(expect_window(&probe, t, NOTEPAD, "typed", |_, e, u| e && u));
    let t = Instant::now();
    np.set_title("e2e notes.txt - Notepad");
    results.push(expect_window(&probe, t, NOTEPAD, "saved", |_, e, u| {
        !e && !u
    }));
    let t = Instant::now();
    np.set_title("*e2e notes.txt - Notepad");
    results.push(expect_window(
        &probe,
        t,
        NOTEPAD,
        "typed again",
        |_, e, u| e && !u,
    ));
    np.close();

    for app in [WORD, EXCEL, POWERPOINT] {
        guard.check();
        let t = Instant::now();
        let Some(mut o) = OfficeApp::start(app) else {
            results.push(format!(
                "{app}: skipped (not installed, or the owner has it open)"
            ));
            continue;
        };
        assert!(ui::activate(o.hwnd), "{app} never came to the front");
        results.push(expect_window(&probe, t, app, "new", |doc, e, u| {
            doc.is_none() && !e && u
        }));
        o.type_into();
        results.push(expect_window(&probe, t, app, "typed", |_, e, u| e && u));
        let ext = match app {
            WORD => "docx",
            EXCEL => "xlsx",
            _ => "pptx",
        };
        let path = s.0.join(format!("e2e saved.{ext}"));
        let t = Instant::now();
        o.save_as(&path);
        // As stored: the scratch folder's `<pid>-<ms>` may be masked as a number.
        let want = kudu_core::privacy::redact(&path.display().to_string()).into_owned();
        results.push(expect_window(&probe, t, app, "saved", |doc, e, u| {
            doc == Some(want.as_str()) && !e && !u
        }));
        let t = Instant::now();
        o.type_into();
        results.push(expect_window(&probe, t, app, "typed again", |doc, e, u| {
            doc == Some(want.as_str()) && e && !u
        }));
        drop(o);
    }
    drop(_front);
    d.stop();
    for r in &results {
        eprintln!("{r}");
    }
    let st = stored_events(&s);
    assert!(!window_events(&st, NOTEPAD).is_empty());
}

/// 3. An excluded app: the test app under a password manager's name (KeePassXC, on the default
///    list), with a planted caption, in front. No stored event names it, its caption is in no
///    byte of the store (UTF-8 or UTF-16), and its time counts as excluded.
#[test]
#[ignore]
fn e2e_3_excluded_app() {
    let Some(guard) = Guard::new() else { return };
    let _front = RestoreFront::new();
    let s = Scratch::new("excl");
    let planted = format!("PLANTED-VAULT-{}", now_ms() % 1_000_000);
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let other = TestWindow::start(&s.0, "e2e-other.exe", &["--title", "e2e other window"]);
    let vault = TestWindow::start(
        &s.0,
        "KeePassXC.exe",
        &["--title", &format!("{planted} bank logins - KeePassXC")],
    );
    assert!(ui::activate(other.hwnd));
    sleep(2000);
    guard.check();
    assert!(
        ui::activate(vault.hwnd),
        "the vault never came to the front"
    );
    sleep(6000);
    guard.check();
    assert!(ui::activate(other.hwnd));
    sleep(2000);
    let st = d.status();
    vault.close();
    other.close();
    drop(_front);
    d.stop();
    let events = stored_events(&s);
    for e in &events {
        let text = serde_json::to_string(&e.event.data)
            .unwrap()
            .to_ascii_lowercase();
        assert!(
            !text.contains("keepass"),
            "an event names the vault: {text}"
        );
        assert!(
            !text.contains(&planted.to_ascii_lowercase()),
            "the caption landed: {text}"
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
        for p in [planted.as_str(), "keepassxc", "bank logins"] {
            assert!(!contains(&bytes, p), "{p:?} found in {name}");
        }
    }
    let shown = probe.all_json().to_ascii_lowercase();
    assert!(!shown.contains("keepass") && !shown.contains(&planted.to_ascii_lowercase()));
    let not_read = st.watcher.as_ref().unwrap()["windows_not_read"]
        .as_u64()
        .unwrap();
    assert!(not_read >= 1, "its window was never read ({not_read})");
}

/// 4. Browsers fail closed: Edge, and Chrome if installed, each with a fresh profile, on a local
///    page whose title and file name are planted. The title and URL are never stored (decrypted
///    pages, WAL, raw bytes, the probe), and the time lands under the browser as "page hidden".
#[test]
#[ignore]
fn e2e_4_browsers_fail_closed() {
    let Some(guard) = Guard::new() else { return };
    let _front = RestoreFront::new();
    let s = Scratch::new("browser");
    let planted = format!("PLANTED-PAGE-{}", now_ms() % 1_000_000);
    let page = s.0.join(format!("{planted}-path.html"));
    std::fs::write(
        &page,
        format!("<!doctype html><title>{planted} statement</title><h1>{planted}</h1>"),
    )
    .unwrap();
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let mut tried = Vec::new();
    for (app, exe) in [(EDGE, edge_exe()), (CHROME, chrome_exe())] {
        let Some(exe) = exe else {
            eprintln!("{app} is not installed");
            continue;
        };
        guard.check();
        let b = TestBrowser::start(&exe, &s.0.join(format!("{app}-profile")), &page, &[]);
        sleep(3000);
        assert!(ui::activate(b.hwnd), "{app} never came to the front");
        sleep(6000);
        tried.push(app);
        drop(b);
    }
    if tried.is_empty() {
        skip!("no browser installed");
    }
    let st = d.status();
    drop(_front);
    d.stop();
    let events = stored_events(&s);
    for app in &tried {
        assert!(app_ms(&events, app) >= 4000, "{app}'s time is recorded");
        let windows = window_events(&events, app);
        assert!(!windows.is_empty(), "{app} has window events (page hidden)");
        for w in windows {
            if let EventData::Window {
                title, doc, url, ..
            } = w
            {
                assert!(
                    title.is_empty() && doc.is_none() && url.is_none(),
                    "{app} kept its page"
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
    assert!(probe.all_json().contains("page hidden"));
    eprintln!(
        "browsers {tried:?}; windows never read: {}",
        st.watcher.as_ref().unwrap()["windows_not_read"]
    );
}

/// 5. Redaction live: a Word document saved under a name holding an email address and a
///    card-like number lands redacted, in its path and its caption.
#[test]
#[ignore]
fn e2e_5_redaction_live() {
    let Some(guard) = Guard::new() else { return };
    let _front = RestoreFront::new();
    let s = Scratch::new("redact");
    let d = TestDaemon::start(&s);
    let probe = ProbeLog::start(&d.paths);
    let email = "jane.doe.e2e@example.com";
    let card = "4111 1111 1111 1111";
    let name = format!("report {email} {card}");
    let mut how = "Word";
    if let Some(mut w) = OfficeApp::start(WORD) {
        assert!(ui::activate(w.hwnd));
        guard.check();
        let path = s.0.join(format!("{name}.docx"));
        let t = Instant::now();
        w.save_as(&path);
        // The scratch folder's own name (`<pid>-<ms>`) can be a long enough digit run to be
        // masked too: the whole path goes through the same redaction.
        let want = kudu_core::privacy::redact(
            &s.0.join("report [email] [number].docx")
                .display()
                .to_string(),
        )
        .into_owned();
        expect_window(&probe, t, WORD, "saved", |doc, _, _| {
            doc == Some(want.as_str())
        });
        sleep(2000);
        drop(w);
    } else {
        how = "the test app's caption";
        let win = TestWindow::start(
            &s.0,
            "e2e-editor.exe",
            &["--title", &format!("{name}.txt - Editor")],
        );
        assert!(ui::activate(win.hwnd));
        sleep(4000);
        win.close();
    }
    drop(_front);
    d.stop();
    let events = stored_events(&s);
    let titles: Vec<String> = events
        .iter()
        .filter_map(|e| match &e.event.data {
            EventData::Window { title, .. } if title.contains("report") => Some(title.clone()),
            _ => None,
        })
        .collect();
    assert!(
        titles
            .iter()
            .any(|t| t.contains("[email]") && t.contains("[number]")),
        "{titles:?}"
    );
    for (where_, bytes) in every_byte(&s) {
        for p in [email, card] {
            assert!(!contains(&bytes, p), "{p:?} in {where_}");
        }
    }
    eprintln!("redaction proven through {how}");
}

fn wait_status(paths: &kudu_daemon::paths::Paths, what: &str, f: impl Fn(&StatusReport) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !f(&kudu_e2e::status(paths)) {
        assert!(Instant::now() < deadline, "the daemon didn't see {what}");
        sleep(100);
    }
}

/// 6. Lock and sleep, injected: the session's lock message and the power manager's suspend are
///    posted to the daemon's own watcher window (no other app sees them; the real screen is
///    never locked and the laptop never sleeps). Nothing is recorded while "locked" or
///    "asleep", and recording resumes after each.
#[test]
#[ignore]
fn e2e_6_nothing_recorded_while_locked_or_asleep() {
    use kudu_capture_windows::win::{post_to, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK};
    const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
    const WM_POWERBROADCAST: u32 = 0x0218;
    const PBT_APMSUSPEND: usize = 4;
    const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
    // Without the UI (a screen saver, someone at the laptop) the test runs on the idle
    // heartbeats alone; with it, two test windows are switched to and fro as well.
    let guard = Guard::optional();
    let _front = RestoreFront::new();
    let s = Scratch::new("lock");
    let d = TestDaemon::start(&s);
    let wins = guard.as_ref().map(|_| {
        (
            TestWindow::start(&s.0, "e2e-a.exe", &["--title", "e2e window a"]),
            TestWindow::start(&s.0, "e2e-b.exe", &["--title", "e2e window b"]),
        )
    });
    let activate = |h: Option<isize>| {
        if let (Some(g), Some(h)) = (&guard, h) {
            g.check();
            assert!(ui::activate(h), "a test window never came to the front");
        }
    };
    let a = wins.as_ref().map(|w| w.0.hwnd);
    let b = wins.as_ref().map(|w| w.1.hwnd);
    let w = d.watcher_window();
    let mut spans = Vec::new();
    for (what, start, end) in [
        (
            "the lock",
            (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK),
            (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK),
        ),
        (
            "the sleep",
            (WM_POWERBROADCAST, PBT_APMSUSPEND),
            (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC),
        ),
    ] {
        activate(a);
        sleep(3000);
        assert!(post_to(w, start.0, start.1));
        wait_status(&d.paths, what, |st| st.locked || st.asleep);
        let from = now_ms();
        for h in [b, a, b, a] {
            activate(h);
            sleep(1500);
        }
        let to = now_ms();
        assert!(post_to(w, end.0, end.1));
        wait_status(&d.paths, "the end of it", |st| !st.locked && !st.asleep);
        activate(b);
        sleep(3000);
        spans.push((what, from, to));
    }
    if let Some((a, b)) = wins {
        a.close();
        b.close();
    }
    drop(_front);
    d.stop();
    let events = stored_events(&s);
    for (what, from, to) in &spans {
        for e in &events {
            if matches!(
                e.event.data,
                EventData::App { .. } | EventData::Window { .. } | EventData::Afk { .. }
            ) {
                let inside = e.event.start < to - 1000 && e.event.end > from + 1000;
                assert!(!inside, "recorded during {what}: {:?}", e.event);
            }
        }
        let marker = if *what == "the lock" {
            EventData::Locked
        } else {
            EventData::Asleep
        };
        let m = events
            .iter()
            .find(|e| e.event.data == marker)
            .unwrap_or_else(|| panic!("no {marker:?} interval"));
        assert!(
            m.event.start <= from + 500 && m.event.end >= to - 500,
            "{what}: {}..{} vs {from}..{to}",
            m.event.start,
            m.event.end
        );
        let resumed = |e: &kudu_core::model::StoredEvent| match &e.event.data {
            EventData::App { app_id, .. } => guard.is_none() || app_id == "e2e-b.exe",
            EventData::Afk { .. } => guard.is_none(),
            _ => false,
        };
        assert!(
            events
                .iter()
                .filter(|e| e.event.start >= to - 500)
                .any(resumed),
            "recording resumed after {what}"
        );
    }
}

fn pid_of(paths: &kudu_daemon::paths::Paths) -> Option<u32> {
    let mut c = kudu_daemon::client::Client::connect(paths).ok()??;
    let r = c.request(&Request::Status).ok()?;
    let st: StatusReport = serde_json::from_value(r.data?).ok()?;
    Some(st.pid)
}

/// 7. Crash and restart: `taskkill /F` the daemon under its supervisor (what the login item
///    runs). It comes back, the store passes its integrity checks, and at most 5 s (one flush
///    interval, plus a tick) is lost.
#[test]
#[ignore]
fn e2e_7_taskkill_under_the_supervisor() {
    let guard = Guard::optional();
    let _front = RestoreFront::new();
    let s = Scratch::new("crash");
    let mut sup = Command::new(kudu_bin())
        .arg("--db")
        .arg(s.db())
        .arg("--dev-key-file")
        .arg(s.key_file())
        .args(["daemon", "--supervise"])
        .spawn()
        .expect("the supervisor");
    let paths = s.paths();
    wait_for_socket(&paths, Duration::from_secs(20));
    let wins = guard.as_ref().map(|_| {
        (
            TestWindow::start(&s.0, "e2e-a.exe", &["--title", "e2e window a"]),
            TestWindow::start(&s.0, "e2e-b.exe", &["--title", "e2e window b"]),
        )
    });
    let pid1 = pid_of(&paths).unwrap();
    match (&guard, &wins) {
        (Some(g), Some((a, b))) => {
            for h in [a.hwnd, b.hwnd, a.hwnd, b.hwnd, a.hwnd, b.hwnd] {
                g.check();
                ui::activate(h);
                sleep(1100);
            }
        }
        // No UI: the idle heartbeats (one a second while idle) are what is recorded.
        _ => sleep(6600),
    }
    // Somewhere inside a flush interval.
    sleep((now_ms() % 4000) as u64);
    let kill_at = now_ms();
    let out = Command::new("taskkill")
        .args(["/F", "/PID", &pid1.to_string()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "taskkill: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let pid2 = loop {
        sleep(100);
        if let Some(p) = pid_of(&paths) {
            if p != pid1 {
                break p;
            }
        }
        if Instant::now() > deadline {
            let _ = sup.kill();
            panic!("the supervisor did not restart the daemon within 30 s");
        }
    };
    let restarted_after = now_ms() - kill_at;
    if let Some((a, _)) = &wins {
        ui::activate(a.hwnd);
    }
    sleep(2500);
    let mut c = kudu_daemon::client::Client::connect(&paths)
        .unwrap()
        .unwrap();
    let _ = c.request(&Request::Shutdown);
    let deadline = Instant::now() + Duration::from_secs(20);
    let sup_status = loop {
        if let Ok(Some(st)) = sup.try_wait() {
            break st;
        }
        assert!(
            Instant::now() < deadline,
            "the supervisor didn't stop after a clean stop"
        );
        sleep(100);
    };
    if let Some((a, b)) = wins {
        a.close();
        b.close();
    }
    drop(_front);
    assert!(
        sup_status.success(),
        "the supervisor exits cleanly: {sup_status:?}"
    );
    let store = kudu_core::store::Store::open_with_key(&s.db(), &s.key()).unwrap();
    store
        .integrity_check()
        .expect("integrity after taskkill /F");
    drop(store);
    let events = stored_events(&s);
    // How far the store covers up to the kill. An event that continued across the restart (the
    // same state, within the pulse) covers it up to the kill.
    let last_before = events
        .iter()
        .filter(|e| e.event.start <= kill_at)
        .map(|e| e.event.end.min(kill_at))
        .max()
        .expect("events before the kill");
    let lost = kill_at - last_before;
    eprintln!("pid {pid1} killed, pid {pid2} answered {restarted_after} ms later; lost {lost} ms");
    assert!(
        lost <= 6_500,
        "lost {lost} ms (a 5 s flush interval plus a tick)"
    );
    assert!(
        events.iter().any(|e| e.event.start > kill_at),
        "recording went on after the restart"
    );
}

/// 7b. The real login item, with a test label: `install` copies the binary, writes the Run
///    value, creates the key in Credential Manager (a test account) and starts the supervisor;
///    `install`'s output, read through a pipe from PowerShell, ends (the supervisor holds no
///    handle of its caller's);
///    `taskkill /F` of the daemon is undone by the supervisor; `uninstall` removes the value,
///    stops the daemon and removes the copy; `wipe` removes the store and the key.
#[test]
#[ignore]
fn e2e_7b_install_and_uninstall_the_login_item() {
    let s = Scratch::new("install");
    let label = format!("{}.e2e", kudu_brand::ACTIVE.windows_run_value());
    let account = format!("e2e-{}", std::process::id());
    let kudu = |args: &[&str]| {
        let out = Command::new(kudu_bin())
            .arg("--db")
            .arg(s.db())
            .args(["--keychain-account", &account])
            .args(args)
            .output()
            .unwrap();
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    // `install` as a script or a remote session runs it: through PowerShell, its output read
    // through a pipe until the pipe closes. The supervisor it leaves running must not hold that
    // pipe (it once inherited it, and the reader waited forever).
    let q = |p: &str| format!("'{}'", p.replace('\'', "''"));
    let script = format!(
        "& {} --db {} --keychain-account {} install --label {} 2>&1 | ForEach-Object {{ \"$_\" }}; exit $LASTEXITCODE",
        q(&kudu_bin().display().to_string()),
        q(&s.db().display().to_string()),
        q(&account),
        q(&label)
    );
    let mut ps = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut pipe = ps.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut pipe, &mut text);
        let _ = tx.send(text);
    });
    let read = rx.recv_timeout(Duration::from_secs(60));
    if read.is_err() {
        // PowerShell itself waits on the same pipe.
        let _ = ps.kill();
    }
    let ok = ps.wait().unwrap().success();
    let cleanup = || {
        let _ = kudu(&["uninstall", "--label", &label]);
        let _ = kudu(&["wipe", "--yes"]);
    };
    let Ok(text) = read else {
        cleanup();
        panic!("install's output never closed: the supervisor holds the reader's pipe");
    };
    if !ok {
        cleanup();
        panic!("install: {text}");
    }
    assert!(text.contains("login item"), "{text}");
    let value = kudu_daemon::win::run_value(&label).unwrap();
    let paths = s.paths();
    let pid1 = pid_of(&paths);
    let installed = kudu_daemon::winlogin::installed_exe(&kudu_brand::ACTIVE, &label).unwrap();
    let mut restarted = None;
    if let Some(pid1) = pid1 {
        let kill_at = Instant::now();
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &pid1.to_string()])
            .output();
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Some(p) = pid_of(&paths) {
                if p != pid1 {
                    restarted = Some(kill_at.elapsed());
                    break;
                }
            }
            sleep(100);
        }
    }
    let (ok_un, text_un) = kudu(&["uninstall", "--label", &label]);
    let gone = wait_gone(&paths, Duration::from_secs(20));
    let value_after = kudu_daemon::win::run_value(&label).unwrap();
    let exe_after = installed.exists();
    let (ok_wipe, text_wipe) = kudu(&["wipe", "--yes"]);
    let key_after = {
        use kudu_core::key::KeyProvider;
        kudu_core::key::KeychainKeyProvider::new(account.clone())
            .load()
            .unwrap()
    };
    assert!(
        value.as_deref().is_some_and(|v| v.contains("--supervise")),
        "{value:?}"
    );
    assert!(pid1.is_some(), "the installed daemon answered");
    assert!(restarted.is_some(), "the supervisor restarted the daemon");
    assert!(ok_un, "uninstall: {text_un}");
    assert!(gone, "the daemon stopped");
    assert!(value_after.is_none(), "the Run value is gone");
    assert!(!exe_after, "the installed copy is gone");
    assert!(ok_wipe, "wipe: {text_wipe}");
    assert!(key_after.is_none(), "the Credential Manager entry is gone");
    eprintln!(
        "installed, restarted {:?} after taskkill /F, uninstalled and wiped",
        restarted.unwrap()
    );
}

/// 8. IPC through the real binary: the pipe's ACL holds this user and SYSTEM only; a second
///    daemon on the same store is refused; a pause through the pipe (`kudu pause`) records
///    nothing. (A client with another SID is refused: unit-tested on the check, since this PC
///    has no second user to try it with.)
#[test]
#[ignore]
fn e2e_8_pipe_acl_second_daemon_and_pause() {
    let guard = Guard::optional();
    let _front = RestoreFront::new();
    let s = Scratch::new("ipc");
    let d = TestDaemon::start(&s);
    let sddl = d.client().pipe_sddl().unwrap();
    let me = kudu_daemon::win::user_sid().unwrap();
    eprintln!("pipe security: {}", sddl.replace(&me, "<user>"));
    let dacl = sddl.split("D:").nth(1).expect("a DACL");
    let trustees: Vec<&str> = dacl
        .split(')')
        .filter(|a| a.contains('('))
        .map(|a| a.rsplit(';').next().unwrap())
        .collect();
    assert!(!trustees.is_empty());
    for t in &trustees {
        assert!(*t == me || *t == "SY", "the pipe lets {t} in: {sddl}");
    }
    assert!(trustees.contains(&me.as_str()));
    assert!(dacl.starts_with('P'), "inheritance blocked: {sddl}");
    // A second daemon on the same store.
    let second = Command::new(kudu_bin())
        .arg("--db")
        .arg(s.db())
        .arg("--dev-key-file")
        .arg(s.key_file())
        .arg("daemon")
        .output()
        .unwrap();
    assert_eq!(
        second.status.code(),
        Some(kudu_daemon::run::EXIT_ALREADY_RUNNING),
        "a second daemon is refused: {}",
        String::from_utf8_lossy(&second.stderr)
    );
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
    let wins = guard.as_ref().map(|_| {
        (
            TestWindow::start(&s.0, "e2e-a.exe", &["--title", "e2e window a"]),
            TestWindow::start(&s.0, "e2e-b.exe", &["--title", "e2e window b"]),
        )
    });
    let activate = |pick: fn(&(TestWindow, TestWindow)) -> isize| {
        if let (Some(g), Some(w)) = (&guard, &wins) {
            g.check();
            ui::activate(pick(w));
        }
    };
    let a = |w: &(TestWindow, TestWindow)| w.0.hwnd;
    let b = |w: &(TestWindow, TestWindow)| w.1.hwnd;
    activate(a);
    sleep(2000);
    assert!(cli(&["pause"]).contains("paused"));
    let paused_at = now_ms();
    for h in [b, a, b] {
        activate(h);
        sleep(1500);
    }
    let resumed_at = now_ms();
    assert!(cli(&["resume"]).contains("resumed"));
    activate(b);
    sleep(2500);
    let status = cli(&["status"]);
    assert!(status.contains("daemon: running"), "{status}");
    if let Some((a, b)) = wins {
        a.close();
        b.close();
    }
    drop(_front);
    d.stop();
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
    if guard.is_some() {
        assert!(app_ms(&events, "e2e-b.exe") > 0, "recording resumed");
    } else {
        assert!(
            events.iter().any(|e| e.event.start >= resumed_at - 500),
            "recording resumed"
        );
    }
}

/// 9. The budget workload (run by `scripts/budget-windows.ps1` beside the harness, not alone):
///    for the product's `BUDGET_SWITCH_S` seconds (default 2700), an app switch about every
///    6 s across the test apps (the Notepad stand-in, typed into each time it comes forward; an
///    Explorer window; a fresh-profile Edge on a page), then it closes them. The quiet part of
///    the hour is the script's. If the UI can't be driven (a screen saver, someone at the
///    laptop), nothing is switched and the hour is an idle one; if someone touches the laptop
///    mid-run, switching stops for good.
#[test]
#[ignore]
fn budget_workload() {
    let secs: u64 = std::env::var(kudu_brand::env_var("BUDGET_SWITCH_S"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2700);
    let end = Instant::now() + Duration::from_secs(secs);
    let Some(guard) = Guard::optional() else {
        eprintln!("workload: no switching (the UI can't be driven); waiting {secs} s");
        while Instant::now() < end {
            sleep(1000);
        }
        return;
    };
    let _front = RestoreFront::new();
    let s = Scratch::new("budget");
    let folder = s.0.join(format!("e2e-budget-{}", now_ms() % 100_000));
    std::fs::create_dir_all(&folder).unwrap();
    let page = s.0.join("page.html");
    std::fs::write(
        &page,
        "<!doctype html><title>budget page</title><h1>budget</h1>",
    )
    .unwrap();
    let editor = TestWindow::start(&s.0, NOTEPAD, &["--editor", "Notepad"]);
    let other = TestWindow::start(&s.0, "e2e-other.exe", &["--title", "e2e other window"]);
    let explorer = ExplorerWindow::open(&folder);
    // Windows the caller opened and owns (scripts\other-apps-windows.ps1 passes its measured
    // Edge): switched to like the rest, never closed here, and they stand in for our own Edge.
    let theirs: Vec<isize> = std::env::var(kudu_brand::env_var("WORKLOAD_HWNDS"))
        .unwrap_or_default()
        .split(',')
        .filter_map(|h| h.trim().parse().ok())
        .collect();
    let edge = if theirs.is_empty() {
        edge_exe().map(|e| TestBrowser::start(&e, &s.0.join("edge"), &page, &[]))
    } else {
        None
    };
    let mut ring: Vec<isize> = vec![editor.hwnd, other.hwnd];
    if let Some(x) = &explorer {
        ring.push(x.hwnd);
    }
    if let Some(b) = &edge {
        ring.push(b.hwnd);
    }
    ring.extend(&theirs);
    eprintln!(
        "workload: {} windows (Explorer {}, our Edge {}, the caller's {})",
        ring.len(),
        explorer.is_some(),
        edge.is_some(),
        theirs.len()
    );
    let (mut switches, mut typed) = (0u64, 0u64);
    let mut i = 0usize;
    while Instant::now() < end {
        if std::panic::catch_unwind(|| guard.check()).is_err() {
            eprintln!("workload: someone used the laptop; switching stops here");
            break;
        }
        let h = ring[i % ring.len()];
        i += 1;
        if ui::activate(h) {
            switches += 1;
            if h == editor.hwnd && ui::foreground() == h {
                ui::type_text(h, "budget typing ");
                typed += 1;
            }
        }
        sleep(4000 + (now_ms() % 4000) as u64);
    }
    drop(edge);
    drop(explorer);
    other.close();
    editor.close();
    drop(_front);
    eprintln!("workload: {switches} switches, typed {typed} times");
    while Instant::now() < end {
        sleep(1000);
    }
}

/// 2b. Office's document signals, live, without the focus: Word, Excel and PowerPoint started by
///    the test through COM (each only if the owner doesn't have it open), driven through the
///    states of test 2, and each state read the way the daemon reads it: the window's caption
///    with `GetWindowTextW`, the document through the real `OfficeReader` (COM, with its
///    timeout), and the Windows rules (`doc::window_obs`). It needs no window in front, so it
///    runs behind a screen saver; the focus path is test 2's.
#[test]
#[ignore]
fn e2e_2b_office_signals_without_focus() {
    use kudu_capture_windows::doc::{office_kind, window_obs};
    use kudu_capture_windows::win::{office::OfficeReader, sys};
    use kudu_watcher::doc::{DocStrings, WindowSnapshot};
    let Some(guard) = Guard::idle_only() else {
        return;
    };
    let s = Scratch::new("office");
    let mut reader = OfficeReader::new();
    let mut results = Vec::new();
    let mut ran = 0;
    for app in [WORD, EXCEL, POWERPOINT] {
        guard.check();
        let Some(mut o) = OfficeApp::start(app) else {
            results.push(format!(
                "{app}: skipped (not installed, or the owner has it open)"
            ));
            continue;
        };
        ran += 1;
        let hwnd = windows::Win32::Foundation::HWND(o.hwnd as *mut _);
        let kind = office_kind(app).unwrap();
        // Read like the daemon does, waiting up to 10 s for the state to show.
        let mut read = |reader: &mut OfficeReader,
                        what: &str,
                        want: &dyn Fn(&kudu_capture::WindowObs) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                reader.clear_backoff();
                let d = reader.read(hwnd, kind);
                let snap = WindowSnapshot {
                    title: sys::caption(hwnd),
                    document: d.as_ref().map(|d| d.full_name.clone()),
                    app_edited: d.as_ref().map(|d| !d.saved),
                    app_untitled: d.as_ref().map(|d| d.never_saved),
                    ..Default::default()
                };
                let obs = window_obs(app, &snap, &DocStrings::english());
                if want(&obs) {
                    results.push(format!(
                        "{app} {what}: doc {}, edited {}, untitled {} (COM answered: {})",
                        if obs.path.is_some() {
                            "the saved path"
                        } else {
                            "none"
                        },
                        obs.edited,
                        obs.untitled,
                        d.is_some()
                    ));
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "{app} {what}: got {obs:?} (COM: {d:?})"
                );
                sleep(500);
            }
        };
        read(&mut reader, "new", &|w| {
            w.path.is_none() && !w.edited && w.untitled
        });
        o.type_into();
        read(&mut reader, "typed", &|w| w.edited && w.untitled);
        let ext = match app {
            WORD => "docx",
            EXCEL => "xlsx",
            _ => "pptx",
        };
        let path = s.0.join(format!("e2e saved.{ext}"));
        o.save_as(&path);
        let want = path.display().to_string();
        read(&mut reader, "saved", &|w| {
            w.path.as_deref() == Some(want.as_str()) && !w.edited && !w.untitled
        });
        o.type_into();
        read(&mut reader, "typed again", &|w| {
            w.path.as_deref() == Some(want.as_str()) && w.edited && !w.untitled
        });
        drop(o);
    }
    for r in &results {
        eprintln!("{r}");
    }
    eprintln!(
        "office reader: {} calls, {} timeouts, {} failures",
        reader.calls, reader.timeouts, reader.failures
    );
    if ran == 0 {
        skip!("no Office app could be started");
    }
}
