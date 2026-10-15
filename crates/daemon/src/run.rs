//! The `daemon` command: wires the recorder thread, the socket and (on macOS) the watcher on the main
//! thread's run loop. SIGTERM and SIGINT flush and exit; `kill -9` loses at most the last 5 s.

use crate::lock::{self, StoreLock};
use crate::paths::Paths;
use crate::server::{self, Server};
use crate::service::{self, ChannelSink, Msg, Service, ServiceConfig};
use kudu_core::key::KeyProvider;
use kudu_core::privacy::Policy;
use kudu_core::Ms;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

pub struct DaemonOptions {
    pub db: PathBuf,
    pub keys: Box<dyn KeyProvider + Send>,
    /// The host name for new stores; default: the machine's local host name.
    pub host: Option<String>,
    /// Also observe the test-only lock notifications (end-to-end tests).
    pub test_notifications: bool,
    pub flush_every_ms: Ms,
    /// Tests only: treat this app as the one in front for the browser extension's tab, whatever
    /// the watcher says (a headless browser is never in front).
    pub test_frontmost: Option<String>,
}

fn log(msg: impl AsRef<str>) {
    eprintln!(
        "{} daemon [{}]: {}",
        kudu_brand::BIN,
        std::process::id(),
        msg.as_ref()
    );
}

/// Signals that stop the daemon cleanly. They are blocked in every thread and taken by one
/// thread with `sigwait`, so no handler runs in the middle of a write.
#[cfg(unix)]
mod signals {
    pub fn block() -> libc::sigset_t {
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGTERM);
            libc::sigaddset(&mut set, libc::SIGINT);
            libc::sigaddset(&mut set, libc::SIGHUP);
            libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            set
        }
    }

    /// Waits for one of the blocked signals; returns its number.
    pub fn wait(set: &libc::sigset_t) -> i32 {
        let mut sig = 0;
        unsafe { libc::sigwait(set, &mut sig) };
        sig
    }
}

/// Never lets the Keychain show a dialog from the daemon: a key it may not read is an error
/// (`status` explains it), not a prompt waiting for someone who isn't there.
#[cfg(target_os = "macos")]
pub fn keychain_without_ui() {
    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SecKeychainSetUserInteractionAllowed(state: u8) -> i32;
    }
    unsafe { SecKeychainSetUserInteractionAllowed(0) };
}

/// Everything the daemon creates (database, WAL, socket, lock) is private to the user.
pub fn private_umask() {
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
}

fn prepare(opts: &DaemonOptions) -> Result<(Paths, StoreLock), String> {
    private_umask();
    let paths = Paths::for_db(&opts.db);
    paths
        .ensure_dir()
        .map_err(|e| format!("cannot create {}: {e}", paths.dir.display()))?;
    let lock = lock::try_lock(&paths.lock)
        .map_err(|e| format!("cannot open {}: {e}", paths.lock.display()))?
        .ok_or_else(|| {
            format!(
                "another daemon is already running for {}",
                paths.db.display()
            )
        })?;
    Ok((paths, lock))
}

fn quit(tx: &Sender<Msg>, service: JoinHandle<()>) {
    let (dtx, drx) = mpsc::channel();
    if tx.send(Msg::Quit(dtx)).is_ok() {
        let _ = drx.recv_timeout(Duration::from_secs(30));
    }
    let _ = service.join();
}

#[cfg(target_os = "macos")]
struct MacInfo(Arc<Mutex<kudu_capture_macos::core::WatcherStatus>>);

#[cfg(target_os = "macos")]
impl service::WatcherInfo for MacInfo {
    fn accessibility(&self) -> Option<bool> {
        self.0.lock().ok().map(|s| s.accessibility)
    }
    fn idle(&self) -> Option<bool> {
        self.0.lock().ok().map(|s| s.idle)
    }
    fn help(&self) -> Option<String> {
        (self.accessibility() == Some(false)).then(accessibility_help_monterey)
    }
    fn status(&self) -> serde_json::Value {
        self.0
            .lock()
            .ok()
            .and_then(|s| serde_json::to_value(&*s).ok())
            .unwrap_or_default()
    }
}

/// macOS 12's wording. Newer systems call it System Settings → Privacy & Security (I5b).
pub fn accessibility_help_monterey() -> String {
    format!(
        "Accessibility is not granted, so window titles and documents are not recorded (apps, \
         idle, lock and sleep still are). To grant it: System Preferences → Security & Privacy → \
         Privacy → Accessibility, click the lock to make changes, then tick \"{}\" (or click + \
         and add ~/Applications/{}). The daemon notices within 30 seconds; no restart is needed.",
        kudu_brand::ACTIVE.display_name,
        kudu_brand::ACTIVE.app_bundle
    )
}

/// Runs the daemon until SIGTERM or SIGINT.
pub fn run(opts: DaemonOptions) -> Result<(), String> {
    let (paths, _lock) = prepare(&opts)?;
    #[cfg(target_os = "macos")]
    keychain_without_ui();
    #[cfg(unix)]
    let sigset = signals::block();

    let policy = Arc::new(RwLock::new(Policy::default()));
    let service = Service::open(ServiceConfig {
        paths: paths.clone(),
        keys: opts.keys,
        host: opts.host.unwrap_or_else(crate::host::host_name),
        flush_every_ms: opts.flush_every_ms,
        watcher: None,
        policy: Some(policy.clone()),
    });
    let mut service = service;
    service.set_test_frontmost(opts.test_frontmost.clone());
    service.set_auto_job(crate::service::AutoJob::for_store(&paths));
    let host = service.host().to_string();
    let has_store = service.store_error().is_none();
    if let Some(e) = service.store_error() {
        log(format!(
            "started without a store (nothing is recorded): {e}"
        ));
    }
    let (tx, rx) = service::channel();
    // Bound now, so a bad socket path stops the daemon before anything starts; answered only
    // once the watcher has reported its first state, so the first `status` (the one `install`
    // prints) never shows the watcher's defaults (Accessibility "not granted").
    let listener = server::bind(&paths).map_err(|e| e.to_string())?;

    #[cfg(target_os = "macos")]
    {
        use kudu_capture::Watcher;
        use kudu_capture_macos::core::Config;
        use kudu_capture_macos::macos::{self, strings, MacOptions, MacWatcher};
        let mut service = service;
        let skip = {
            let policy = policy.clone();
            Arc::new(move |app: &str| {
                kudu_core::privacy::is_browser(app)
                    // Fail closed: if the policy can't be read, don't read the window.
                    || policy.read().map(|p| p.app_excluded(app)).unwrap_or(true)
            })
        };
        let mut cfg = Config::new(host.clone(), skip, strings::doc_strings());
        let tick_tx = Mutex::new(tx.clone());
        cfg.on_tick = Some(Arc::new(move |now| {
            if let Ok(t) = tick_tx.lock() {
                let _ = t.send(Msg::Tick(now));
            }
        }));
        let mut watcher = MacWatcher::new(
            cfg,
            MacOptions {
                test_notifications: opts.test_notifications,
                ..MacOptions::new()
            },
        );
        service.set_watcher(Box::new(MacInfo(watcher.status_handle())));
        let handle = service.spawn(rx);
        std::thread::Builder::new()
            .name("signals".into())
            .spawn(move || {
                let sig = signals::wait(&sigset);
                log(format!("signal {sig}: flushing and stopping"));
                macos::stop_main_run_loop();
            })
            .map_err(|e| e.to_string())?;
        watcher
            .start(Arc::new(ChannelSink(Mutex::new(tx.clone()))))
            .map_err(|e| e.to_string())?;
        let server = server::serve(listener, &paths, tx.clone());
        log(format!(
            "{} on {host}; store {}; socket {}; accessibility {}",
            if has_store {
                "recording"
            } else {
                "watching, not recording (no store)"
            },
            paths.db.display(),
            paths.socket.display(),
            if watcher.permission() == kudu_capture::Permission::Granted {
                "granted"
            } else {
                "not granted (app, idle, lock and sleep only)"
            }
        ));
        objc2_core_foundation::CFRunLoop::run();
        let _ = watcher.stop();
        quit(&tx, handle);
        server.shutdown();
    }

    #[cfg(not(target_os = "macos"))]
    {
        log(format!(
            "no watcher for this OS yet (I3); the socket works, nothing is captured. host {host}, store {}",
            if has_store { "open" } else { "not open" }
        ));
        let handle = service.spawn(rx);
        let server = server::serve(listener, &paths, tx.clone());
        let tick_tx = tx.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            if tick_tx.send(Msg::Tick(service::now_ms())).is_err() {
                return;
            }
        });
        #[cfg(unix)]
        {
            let sig = signals::wait(&sigset);
            log(format!("signal {sig}: flushing and stopping"));
        }
        quit(&tx, handle);
        server.shutdown();
    }

    log("stopped");
    Ok(())
}

/// The daemon without a watcher, signals or timer, for tests on any Unix: the test sends
/// signals and ticks itself, as the watcher would, and talks to the real socket.
pub struct Headless {
    pub tx: Sender<Msg>,
    pub paths: Paths,
    server: Option<Server>,
    service: Option<JoinHandle<()>>,
    _lock: StoreLock,
}

impl Headless {
    pub fn start(opts: DaemonOptions) -> Result<Headless, String> {
        let (paths, lock) = prepare(&opts)?;
        let service = Service::open(ServiceConfig {
            paths: paths.clone(),
            keys: opts.keys,
            host: opts.host.unwrap_or_else(|| "test-host".into()),
            flush_every_ms: opts.flush_every_ms,
            watcher: None,
            policy: None,
        });
        let mut service = service;
        service.set_test_frontmost(opts.test_frontmost.clone());
        let (tx, rx) = service::channel();
        let listener = server::bind(&paths).map_err(|e| e.to_string())?;
        let server = server::serve(listener, &paths, tx.clone());
        let handle = service.spawn(rx);
        Ok(Headless {
            tx,
            paths,
            server: Some(server),
            service: Some(handle),
            _lock: lock,
        })
    }

    pub fn sink(&self) -> Arc<ChannelSink> {
        Arc::new(ChannelSink(Mutex::new(self.tx.clone())))
    }

    pub fn tick(&self, now: Ms) {
        let _ = self.tx.send(Msg::Tick(now));
    }

    /// Flushes, closes the store and the socket, as SIGTERM does.
    pub fn shutdown(mut self) {
        if let Some(h) = self.service.take() {
            quit(&self.tx, h);
        }
        if let Some(s) = self.server.take() {
            s.shutdown();
        }
    }
}
