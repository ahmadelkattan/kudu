//! Helpers for the planted end-to-end tests in `tests/`: a `kudu daemon` in a scratch store,
//! app activation, permission checks that never prompt, and scans of the store's bytes.
//! Every test is `#[ignore]`; `scripts/e2e-macos.sh` runs them on a real Mac.
#![cfg(target_os = "macos")]

use kudu_core::key::Key;
use kudu_core::model::{EventData, StoredEvent};
use kudu_core::store::Store;
use kudu_daemon::client::Client;
use kudu_daemon::paths::Paths;
use kudu_daemon::proto::{ProbeEvent, Request, StatusReport};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// The binary under test: `$KUDU_E2E_BIN`, else the workspace's debug build.
pub fn kudu_bin() -> PathBuf {
    if let Some(p) = std::env::var_os(kudu_brand::env_var("E2E_BIN")) {
        return PathBuf::from(p);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for profile in ["debug", "release"] {
        let p = root.join("target").join(profile).join(kudu_brand::BIN);
        if p.exists() {
            return p;
        }
    }
    panic!(
        "build the binary first (cargo build -p kudu-cli) or set {}",
        kudu_brand::env_var("E2E_BIN")
    );
}

/// A short scratch directory under /tmp (socket paths are limited to 103 bytes), removed on
/// drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(tag: &str) -> Scratch {
        let dir = PathBuf::from(format!(
            "/tmp/{}-e2e-{tag}-{}-{}",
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
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `kudu daemon` as a child of the test, on a scratch store with a dev key (never the Keychain).
/// Its Accessibility and Automation rights are those of the app the tests run in (Terminal).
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
        let r = self.client().request(&Request::Status).unwrap();
        assert!(r.ok, "{:?}", r.error);
        serde_json::from_value(r.data.unwrap()).unwrap()
    }

    pub fn request(&self, req: Request) -> serde_json::Value {
        let r = self.client().request(&req).unwrap();
        assert!(r.ok, "{req:?}: {:?}", r.error);
        r.data.unwrap_or_default()
    }

    /// SIGTERM: the daemon flushes and exits.
    pub fn stop(mut self) {
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        panic!("the daemon did not stop within 20 s of SIGTERM");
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

pub fn wait_for_socket(paths: &Paths, limit: Duration) {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Ok(Some(mut c)) = Client::connect(paths) {
            if c.request(&Request::Status).map(|r| r.ok).unwrap_or(false) {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!(
        "no daemon answered on {} within {limit:?}",
        paths.socket.display()
    );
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
        std::thread::sleep(Duration::from_millis(300));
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
            std::thread::sleep(Duration::from_millis(20));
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

pub fn contains(hay: &[u8], needle: &str) -> bool {
    kudu_testkit::contains(hay, needle)
}

pub mod mac {
    //! Activation and permission checks. None of these can show a dialog.
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    use objc2_foundation::NSString;
    use std::time::Duration;

    /// The frontmost app's bundle id, asked of LaunchServices each time. (`NSWorkspace`'s
    /// `frontmostApplication` only updates on the main thread's run loop, which a test thread
    /// doesn't run: it would keep answering with the app that was in front at first use.)
    pub fn frontmost() -> Option<String> {
        let asn = std::process::Command::new("/usr/bin/lsappinfo")
            .arg("front")
            .output()
            .ok()?;
        let asn = String::from_utf8_lossy(&asn.stdout).trim().to_string();
        let out = std::process::Command::new("/usr/bin/lsappinfo")
            .args(["info", "-only", "bundleid", &asn])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let id = text.split('"').nth(3)?.to_string();
        (!id.is_empty()).then_some(id)
    }

    pub fn running(bundle_id: &str) -> Vec<i32> {
        let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(
            &NSString::from_str(bundle_id),
        );
        (0..apps.count())
            .map(|i| apps.objectAtIndex(i).processIdentifier())
            .collect()
    }

    /// Brings a running app to the front without asking it to open a window (no reopen
    /// event, unlike `open -a`).
    pub fn activate_pid(pid: i32) -> bool {
        match NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
            #[allow(deprecated)]
            Some(app) => {
                app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps)
            }
            None => false,
        }
    }

    pub fn activate(bundle_id: &str) -> bool {
        running(bundle_id)
            .first()
            .is_some_and(|&pid| activate_pid(pid))
    }

    /// Waits until `bundle_id` is frontmost.
    pub fn wait_front(bundle_id: &str, limit: Duration) -> bool {
        let deadline = std::time::Instant::now() + limit;
        while std::time::Instant::now() < deadline {
            if frontmost().as_deref() == Some(bundle_id) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Whether this process (and the children it spawns) may read other apps' windows.
    pub fn ax_trusted() -> bool {
        unsafe { objc2_application_services::AXIsProcessTrusted() }
    }

    #[repr(C)]
    struct AEDesc {
        descriptor_type: u32,
        data_handle: *mut std::ffi::c_void,
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn AECreateDesc(t: u32, data: *const u8, size: isize, out: *mut AEDesc) -> i16;
        fn AEDisposeDesc(d: *mut AEDesc) -> i16;
        fn AEDeterminePermissionToAutomateTarget(
            target: *const AEDesc,
            class: u32,
            id: u32,
            ask: u8,
        ) -> i32;
    }

    const fn fourcc(s: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*s)
    }

    /// Whether this process may send Apple Events to `bundle_id`, without asking: 0 granted,
    /// -1743 denied, -1744 would ask, -600 not running.
    pub fn automation(bundle_id: &str) -> i32 {
        let mut d = AEDesc {
            descriptor_type: 0,
            data_handle: std::ptr::null_mut(),
        };
        unsafe {
            AECreateDesc(
                fourcc(b"bund"),
                bundle_id.as_ptr(),
                bundle_id.len() as isize,
                &mut d,
            );
            let r = AEDeterminePermissionToAutomateTarget(&d, fourcc(b"****"), fourcc(b"****"), 0);
            AEDisposeDesc(&mut d);
            r
        }
    }

    pub fn automation_granted(bundle_id: &str) -> bool {
        automation(bundle_id) == 0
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
