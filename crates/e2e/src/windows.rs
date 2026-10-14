//! Windows helpers for the planted end-to-end tests (`tests/windows.rs`).
//!
//! This laptop belongs to someone else, so every UI helper here is careful:
//! - [`ui::Guard`] refuses to start a UI test unless nobody has touched the laptop for the
//!   required time (10 minutes by default), and stops it as soon as real input arrives;
//! - windows are activated with `SetForegroundWindow`, which Windows allows once the foreground
//!   lock has timed out (nobody typed for over 200 s); only if that fails does a test press an
//!   unassigned key first, and it counts that key as its own;
//! - tests close only the windows and processes they started.

use kudu_core::key::Key;
use kudu_core::model::{EventData, StoredEvent};
use kudu_core::store::Store;
use kudu_daemon::client::Client;
use kudu_daemon::paths::Paths;
use kudu_daemon::proto::{ProbeEvent, Request, StatusReport};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

pub fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn built(name: &str) -> PathBuf {
    for profile in ["debug", "release"] {
        let p = workspace()
            .join("target")
            .join(profile)
            .join(format!("{name}.exe"));
        if p.exists() {
            return p;
        }
    }
    panic!("build {name}.exe first (cargo build --workspace)");
}

/// The binary under test: `$KUDU_E2E_BIN`, else the workspace's debug build.
pub fn kudu_bin() -> PathBuf {
    if let Some(p) = std::env::var_os(kudu_brand::env_var("E2E_BIN")) {
        return PathBuf::from(p);
    }
    built(kudu_brand::BIN)
}

/// The test app (`src/bin/test-window.rs`).
pub fn test_window_bin() -> PathBuf {
    built("test-window")
}

/// A scratch directory under `%TEMP%`, removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "{}-e2e-{tag}-{}-{}",
            kudu_brand::BIN,
            std::process::id(),
            now_ms() % 100_000
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    pub fn db(&self) -> PathBuf {
        self.0.join("data").join(kudu_brand::DB_FILE)
    }
    pub fn key_file(&self) -> PathBuf {
        self.0.join("dev.key")
    }
    pub fn paths(&self) -> Paths {
        Paths::for_db(&self.db())
    }
    pub fn key(&self) -> Key {
        let hex = std::fs::read_to_string(self.key_file()).expect("the dev key file");
        Key::from_hex(hex.trim()).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Processes started from here (a test browser) may hold files for a moment.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            sleep(250);
        }
    }
}

/// `kudu daemon` as a child of the test, on a scratch store with a dev key (never Credential
/// Manager), with `--test-notifications` (the lock state isn't reconciled with the session, so
/// a posted lock stays).
pub struct TestDaemon {
    pub child: Child,
    pub paths: Paths,
}

impl TestDaemon {
    pub fn start(s: &Scratch) -> TestDaemon {
        let log = std::fs::File::create(s.0.join(kudu_brand::LOG_FILE)).unwrap();
        let child = Command::new(kudu_bin())
            .arg("--db")
            .arg(s.db())
            .arg("--dev-key-file")
            .arg(s.key_file())
            .args(["daemon", "--test-notifications"])
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("spawn the daemon");
        let d = TestDaemon {
            child,
            paths: s.paths(),
        };
        wait_for_socket(&d.paths, Duration::from_secs(20));
        d
    }

    pub fn client(&self) -> Client {
        Client::connect(&self.paths)
            .unwrap()
            .expect("the daemon answers")
    }

    pub fn status(&self) -> StatusReport {
        status(&self.paths)
    }

    pub fn request(&self, req: Request) -> serde_json::Value {
        let r = self.client().request(&req).unwrap();
        assert!(r.ok, "{req:?}: {:?}", r.error);
        r.data.unwrap_or_default()
    }

    /// A shutdown request: the daemon flushes and exits.
    pub fn stop(mut self) {
        let _ = self.client().request(&Request::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            sleep(100);
        }
        let _ = self.child.kill();
        panic!("the daemon did not stop within 20 s of a shutdown request");
    }

    /// The daemon's watcher window (to post session and power messages to).
    pub fn watcher_window(&self) -> isize {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(h) = kudu_capture_windows::win::watcher_windows(self.child.id()).first() {
                return *h;
            }
            assert!(Instant::now() < deadline, "no watcher window");
            sleep(100);
        }
    }
}

impl Drop for TestDaemon {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub fn status(paths: &Paths) -> StatusReport {
    let mut c = Client::connect(paths).unwrap().expect("the daemon answers");
    let r = c.request(&Request::Status).unwrap();
    assert!(r.ok, "{:?}", r.error);
    serde_json::from_value(r.data.unwrap()).unwrap()
}

pub fn wait_for_socket(paths: &Paths, limit: Duration) {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Ok(Some(mut c)) = Client::connect(paths) {
            if c.request(&Request::Status).map(|r| r.ok).unwrap_or(false) {
                return;
            }
        }
        sleep(100);
    }
    panic!(
        "no daemon answered on {} within {limit:?}",
        paths.socket.display()
    );
}

pub fn wait_gone(paths: &Paths, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if matches!(Client::connect(paths), Ok(None)) {
            return true;
        }
        sleep(200);
    }
    false
}

/// Every probe event, with the instant it arrived, collected on a thread.
pub struct ProbeLog {
    pub events: Arc<Mutex<Vec<(Instant, ProbeEvent)>>>,
}

impl ProbeLog {
    pub fn start(paths: &Paths) -> ProbeLog {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let mut c = Client::connect(paths).unwrap().expect("daemon");
        std::thread::spawn(move || {
            let _ = c.probe(false, |ev| {
                sink.lock().unwrap().push((Instant::now(), ev));
                true
            });
        });
        sleep(300);
        ProbeLog { events }
    }

    /// Waits until an app event naming `app_id` (as stored) arrives after `since`.
    pub fn wait_app(&self, app_id: &str, since: Instant, limit: Duration) -> Option<Duration> {
        let want = app_id.to_ascii_lowercase();
        let deadline = Instant::now() + limit;
        loop {
            {
                let evs = self.events.lock().unwrap();
                for (at, ev) in evs.iter() {
                    if *at >= since && ev.kind == "app" {
                        if let Some(EventData::App { app_id, .. }) = &ev.data {
                            if *app_id == want {
                                return Some(at.duration_since(since));
                            }
                        }
                    }
                }
            }
            if Instant::now() > deadline {
                return None;
            }
            sleep(20);
        }
    }

    /// Waits until a window event satisfying `f` arrives after `since`.
    pub fn wait_window(
        &self,
        since: Instant,
        limit: Duration,
        f: impl Fn(&EventData) -> bool,
    ) -> Option<EventData> {
        let deadline = Instant::now() + limit;
        loop {
            {
                let evs = self.events.lock().unwrap();
                for (at, ev) in evs.iter() {
                    if *at >= since && ev.kind == "window" {
                        if let Some(d) = &ev.data {
                            if f(d) {
                                return Some(d.clone());
                            }
                        }
                    }
                }
            }
            if Instant::now() > deadline {
                return None;
            }
            sleep(50);
        }
    }

    pub fn all_json(&self) -> String {
        let evs = self.events.lock().unwrap();
        serde_json::to_string(&evs.iter().map(|(_, e)| e).collect::<Vec<_>>()).unwrap()
    }
}

/// Every event stored for any host, read straight from the file (the daemon must be stopped).
pub fn stored_events(s: &Scratch) -> Vec<StoredEvent> {
    let store = Store::open_with_key(&s.db(), &s.key()).unwrap();
    let mut all = Vec::new();
    for h in store.hosts().unwrap() {
        all.extend(store.events(&h, 0, i64::MAX / 2).unwrap());
    }
    all
}

/// The decrypted pages and WAL (free space included) and the raw bytes of the store.
pub fn every_byte(s: &Scratch) -> Vec<(&'static str, Vec<u8>)> {
    kudu_testkit::every_byte(&s.db(), &s.key())
}

/// `needle` in `hay` as UTF-8 or as UTF-16 (Windows' own encoding), either case of ASCII.
pub fn contains(hay: &[u8], needle: &str) -> bool {
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
    let find = |n: &[u8]| !n.is_empty() && hay.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    find(needle.as_bytes()) || find(&utf16(needle))
}

/// The milliseconds an app was frontmost, by its stored app id.
pub fn app_ms(events: &[StoredEvent], app: &str) -> i64 {
    let want = app.to_ascii_lowercase();
    events
        .iter()
        .filter(|e| matches!(&e.event.data, EventData::App { app_id, .. } if *app_id == want))
        .map(|e| e.event.duration())
        .sum()
}

/// A persistent PowerShell, for Office through COM: one command line in, its output and a
/// marker out.
pub struct Ps {
    child: Child,
    stdin: ChildStdin,
    lines: std::sync::mpsc::Receiver<String>,
    n: u64,
}

/// The longest one PowerShell line may take (Office starting cold, a save).
pub const PS_TIMEOUT: Duration = Duration::from_secs(90);

impl Ps {
    pub fn start() -> Ps {
        let mut child = Command::new("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("powershell");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for l in out.lines() {
                let Ok(l) = l else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        Ps {
            child,
            stdin,
            lines,
            n: 0,
        }
    }

    /// Runs one line; `Err` with the error text if it threw, or if it took longer than
    /// [`PS_TIMEOUT`] (a dialog the test can't answer, say).
    pub fn run(&mut self, line: &str) -> Result<String, String> {
        self.n += 1;
        let marker = format!("__done_{}__", self.n);
        let cmd = format!(
            // Dot-sourced, so an assignment in the line stays in the session; its output is
            // collected before it is turned into text.
            "try {{ $ErrorActionPreference = 'Stop'; $__out = . {{ {line} }}; $__out | Out-String -Width 400 | Write-Output; Write-Output '{marker}ok' }} catch {{ Write-Output ($_.Exception.Message); Write-Output '{marker}err' }}\n"
        );
        self.stdin
            .write_all(cmd.as_bytes())
            .map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())?;
        let deadline = Instant::now() + PS_TIMEOUT;
        let mut text = String::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let l = match self.lines.recv_timeout(left) {
                Ok(l) => l,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    return Err(format!("timed out after {PS_TIMEOUT:?}: {line}"))
                }
                Err(_) => return Err(format!("PowerShell ended: {text}")),
            };
            let t = l.trim_end();
            if let Some(rest) = t.strip_prefix(&marker) {
                return if rest == "ok" {
                    Ok(text.trim().to_string())
                } else {
                    Err(text.trim().to_string())
                };
            }
            text.push_str(t);
            text.push('\n');
        }
    }
}

impl Drop for Ps {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"exit\n");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            sleep(100);
        }
        let _ = self.child.kill();
    }
}

/// The pids of the processes running `exe` (by image name).
pub fn pids_of(exe: &str) -> Vec<u32> {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {exe}"), "/FO", "CSV", "/NH"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split('"').nth(3)?.parse().ok())
        .collect()
}

/// The test app, copied under the executable name it stands in for, with a window whose caption
/// the test sets.
pub struct TestWindow {
    pub child: Child,
    stdin: ChildStdin,
    pub hwnd: isize,
    pub exe: PathBuf,
}

impl TestWindow {
    /// Copies the test app to `dir\<exe_name>` and starts it.
    pub fn start(dir: &Path, exe_name: &str, args: &[&str]) -> TestWindow {
        let exe = dir.join(exe_name);
        std::fs::copy(test_window_bin(), &exe).unwrap();
        let mut child = Command::new(&exe)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the test window");
        let stdin = child.stdin.take().unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let hwnd: isize = line.trim().strip_prefix("hwnd ").unwrap().parse().unwrap();
        TestWindow {
            child,
            stdin,
            hwnd,
            exe,
        }
    }

    pub fn set_title(&mut self, t: &str) {
        writeln!(self.stdin, "title {t}").unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn close(mut self) {
        let _ = writeln!(self.stdin, "close");
        let _ = self.stdin.flush();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            sleep(50);
        }
        let _ = self.child.kill();
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Ends a process tree this test started (a test browser and its children).
pub fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output();
}

pub mod ui {
    //! Windows, focus and input. Nothing here hooks input or reads another app's contents.
    use super::sleep;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetLastInputInfo, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, LASTINPUTINFO, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow,
        ShowWindow, SW_RESTORE, WM_CLOSE,
    };

    /// The tick count of the last input this test made itself (0: none yet).
    static OURS: AtomicU32 = AtomicU32::new(0);

    pub fn last_input_tick() -> u32 {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        unsafe {
            let _ = GetLastInputInfo(&mut lii);
        }
        lii.dwTime
    }

    pub fn tick() -> u32 {
        unsafe { windows::Win32::System::SystemInformation::GetTickCount() }
    }

    /// Where the tests remember their own input across processes: each test is its own process,
    /// and Windows' last-input time counts the keys a test sent, so without this the next test
    /// would see the laptop "used 0 s ago". Two tick counts: the last real input before the
    /// tests' own, and the tests' last input.
    pub fn ledger() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("{}-e2e-input.txt", kudu_brand::BIN))
    }

    fn read_ledger() -> Option<(u32, u32)> {
        let s = std::fs::read_to_string(ledger()).ok()?;
        let mut it = s.split_whitespace().map(|n| n.parse::<u32>().ok());
        Some((it.next()??, it.next()??))
    }

    /// The tick count of the last input a person made: Windows' last input, unless that was the
    /// tests' own, in which case the real input recorded before it.
    pub fn last_real_input_tick() -> u32 {
        let last = last_input_tick();
        match read_ledger() {
            Some((real, ours)) if ours == last => real,
            _ => last,
        }
    }

    pub fn idle_secs() -> f64 {
        tick().wrapping_sub(last_real_input_tick()) as f64 / 1000.0
    }

    /// How long the laptop must have been left alone before a UI test starts: 10 minutes, or
    /// the product's env var `E2E_IDLE_S` (for a person running the tests at their own desk).
    pub fn required_idle_s() -> f64 {
        std::env::var(kudu_brand::env_var("E2E_IDLE_S"))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(600.0)
    }

    /// Stops a UI test the moment someone uses the laptop: real input is any input newer than
    /// the last this test made.
    pub struct Guard {
        start_input: u32,
    }

    impl Guard {
        /// `None` (the test should skip) unless the laptop has been idle long enough.
        pub fn new() -> Option<Guard> {
            let why = Guard::unavailable();
            if let Some(why) = &why {
                eprintln!("SKIPPED: {why}");
            }
            why.is_none().then(|| Guard {
                start_input: last_input_tick(),
            })
        }

        /// For a test that can do without the UI: the guard when the UI may be driven, else
        /// `None` (said on stderr, not as a skip).
        /// For a test that opens windows but never brings one forward or types (it works behind
        /// a screen saver): only the time without input is required.
        pub fn idle_only() -> Option<Guard> {
            let idle = idle_secs();
            if idle < required_idle_s() {
                eprintln!(
                    "SKIPPED: the laptop was used {idle:.0} s ago; UI tests need {:.0} s without input",
                    required_idle_s()
                );
                return None;
            }
            Some(Guard {
                start_input: last_input_tick(),
            })
        }

        pub fn optional() -> Option<Guard> {
            match Guard::unavailable() {
                Some(why) => {
                    eprintln!("note: no UI driving in this run: {why}");
                    None
                }
                None => Some(Guard {
                    start_input: last_input_tick(),
                }),
            }
        }

        /// Why the UI can't be driven now, if it can't.
        fn unavailable() -> Option<String> {
            let idle = idle_secs();
            if idle < required_idle_s() {
                return Some(format!(
                    "the laptop was used {idle:.0} s ago; UI tests need {:.0} s without input",
                    required_idle_s()
                ));
            }
            if kudu_capture_windows::win::sys::screen_saver_running() {
                return Some(
                    "a screen saver has the screen: no program may bring a window forward or \
                     type until someone wakes it"
                        .into(),
                );
            }
            None
        }

        /// Panics (the test fails and its guards close what it opened) if someone used the
        /// laptop since the test began.
        pub fn check(&self) {
            let last = last_input_tick();
            let ours = OURS.load(Ordering::SeqCst);
            if last != self.start_input && last != ours {
                panic!("someone used the laptop: the UI test stops here");
            }
        }
    }

    pub fn foreground() -> isize {
        unsafe { GetForegroundWindow().0 as isize }
    }

    pub fn window_pid(hwnd: isize) -> u32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
        pid
    }

    pub fn caption(hwnd: isize) -> String {
        unsafe {
            let h = HWND(hwnd as *mut _);
            let len = GetWindowTextLengthW(h);
            let mut buf = vec![0u16; len.max(0) as usize + 1];
            let n = GetWindowTextW(h, &mut buf);
            String::from_utf16_lossy(&buf[..n.max(0) as usize])
        }
    }

    /// Visible top-level windows of a process.
    pub fn windows_of(pid: u32) -> Vec<isize> {
        struct Acc {
            pid: u32,
            out: Vec<isize>,
        }
        unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
            let acc = &mut *(lp.0 as *mut Acc);
            let mut p = 0;
            GetWindowThreadProcessId(h, Some(&mut p));
            if p == acc.pid && IsWindowVisible(h).as_bool() {
                acc.out.push(h.0 as isize);
            }
            true.into()
        }
        let mut acc = Acc {
            pid,
            out: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut acc as *mut Acc as isize));
        }
        acc.out
    }

    /// Visible top-level windows whose caption satisfies `f` (any process).
    pub fn windows_titled(f: impl Fn(&str) -> bool) -> Vec<isize> {
        struct Acc<'a> {
            f: &'a dyn Fn(&str) -> bool,
            out: Vec<isize>,
        }
        unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
            let acc = &mut *(lp.0 as *mut Acc);
            if IsWindowVisible(h).as_bool() && (acc.f)(&caption(h.0 as isize)) {
                acc.out.push(h.0 as isize);
            }
            true.into()
        }
        let mut acc = Acc {
            f: &f,
            out: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut acc as *mut Acc as isize));
        }
        acc.out
    }

    pub fn wait_for(limit: Duration, mut f: impl FnMut() -> Option<isize>) -> Option<isize> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(h) = f() {
                return Some(h);
            }
            if Instant::now() > deadline {
                return None;
            }
            sleep(100);
        }
    }

    fn send(inputs: &[INPUT]) {
        let real = last_real_input_tick();
        unsafe {
            SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
        }
        let ours = last_input_tick();
        OURS.store(ours, Ordering::SeqCst);
        let _ = std::fs::write(ledger(), format!("{real} {ours}"));
    }

    fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    /// Brings `hwnd` to the front and waits until it is there.
    pub fn activate(hwnd: isize) -> bool {
        let h = HWND(hwnd as *mut _);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            for attempt in 0..4 {
                if attempt > 0 {
                    // The foreground lock: an unassigned key makes this process the last to
                    // have had input, which lets it set the foreground.
                    send(&[
                        key(0x88, 0, KEYBD_EVENT_FLAGS(0)),
                        key(0x88, 0, KEYEVENTF_KEYUP),
                    ]);
                }
                let _ = SetForegroundWindow(h);
                let deadline = Instant::now() + Duration::from_millis(1500);
                while Instant::now() < deadline {
                    if GetForegroundWindow() == h {
                        return true;
                    }
                    sleep(25);
                }
            }
        }
        false
    }

    /// Types `text` into the foreground window, which must be `hwnd`.
    pub fn type_text(hwnd: isize, text: &str) {
        assert_eq!(foreground(), hwnd, "typing only into the test's own window");
        let mut inputs = Vec::new();
        for u in text.encode_utf16() {
            inputs.push(key(0, u, KEYEVENTF_UNICODE));
            inputs.push(key(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
        send(&inputs);
    }

    /// Ctrl+S to the foreground window, which must be `hwnd`.
    pub fn ctrl_s(hwnd: isize) {
        assert_eq!(foreground(), hwnd, "keys only into the test's own window");
        const CTRL: u16 = 0x11;
        const S: u16 = 0x53;
        send(&[
            key(CTRL, 0, KEYBD_EVENT_FLAGS(0)),
            key(S, 0, KEYBD_EVENT_FLAGS(0)),
            key(S, 0, KEYEVENTF_KEYUP),
            key(CTRL, 0, KEYEVENTF_KEYUP),
        ]);
    }

    pub fn close(hwnd: isize) {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    /// Puts back the window that was in front when the test began.
    pub struct RestoreFront(isize);

    impl RestoreFront {
        pub fn new() -> RestoreFront {
            RestoreFront(foreground())
        }
    }

    impl Default for RestoreFront {
        fn default() -> Self {
            RestoreFront::new()
        }
    }

    impl Drop for RestoreFront {
        fn drop(&mut self) {
            if self.0 != 0 {
                activate(self.0);
            }
        }
    }
}

/// Skips a test with a reason, in a form the runner script greps.
#[macro_export]
macro_rules! skip {
    ($($arg:tt)*) => {{
        eprintln!("SKIPPED: {}", format!($($arg)*));
        return;
    }};
}
