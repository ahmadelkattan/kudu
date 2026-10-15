//! The `daemon` command on Windows: the recorder thread, the named pipe and the watcher's
//! thread. Ctrl-C, closing its console, a `shutdown` request on the pipe and the session
//! logging off all flush and exit; `taskkill /F` loses at most the last 5 s.
//!
//! `daemon --supervise` is the login item's process: it runs the daemon as its child, with no
//! window, its stderr in the log, and starts it again when it dies (the equivalent of
//! launchd's `KeepAlive`, [`supervise`]).

use crate::lock::{self, StoreLock};
use crate::paths::Paths;
use crate::server::{self, Server};
use crate::service::{self, ChannelSink, Msg, Service, ServiceConfig};
use kudu_core::key::KeyProvider;
use kudu_core::privacy::Policy;
use kudu_core::Ms;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct DaemonOptions {
    pub db: PathBuf,
    pub keys: Box<dyn KeyProvider + Send>,
    /// The host name for new stores; default: the computer's name.
    pub host: Option<String>,
    /// Don't reconcile the lock state with the session (end-to-end tests post lock messages).
    pub test_notifications: bool,
    pub flush_every_ms: Ms,
    /// Tests only: treat this app as the one in front for the browser extension's tab.
    pub test_frontmost: Option<String>,
}

/// The daemon's exit code when another daemon already owns the store: the supervisor stops
/// rather than retrying.
pub const EXIT_ALREADY_RUNNING: i32 = 3;

fn log(msg: impl AsRef<str>) {
    eprintln!(
        "{} daemon [{}]: {}",
        kudu_brand::BIN,
        std::process::id(),
        msg.as_ref()
    );
}

/// Nothing to do on Windows: the data folder in the user's profile is private to the user
/// (the user, SYSTEM and administrators), and files inherit that.
pub fn private_umask() {}

fn prepare(opts: &DaemonOptions) -> Result<(Paths, StoreLock), String> {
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

struct WinInfo(Arc<Mutex<kudu_capture_windows::win::WinStatus>>);

impl service::WatcherInfo for WinInfo {
    fn accessibility(&self) -> Option<bool> {
        // Windows needs no grant.
        None
    }
    fn idle(&self) -> Option<bool> {
        self.0.lock().ok().map(|s| s.core.idle)
    }
    fn help(&self) -> Option<String> {
        None
    }
    fn status(&self) -> serde_json::Value {
        self.0
            .lock()
            .ok()
            .and_then(|s| serde_json::to_value(&*s).ok())
            .unwrap_or_default()
    }
}

/// Where Ctrl-C and console-close send the stop.
static STOP: OnceLock<Mutex<Sender<String>>> = OnceLock::new();

fn request_stop(why: &str) {
    if let Some(tx) = STOP.get() {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(why.to_string());
        }
    }
}

unsafe extern "system" fn on_console(ctrl: u32) -> windows::core::BOOL {
    // CTRL_C, CTRL_BREAK, CTRL_CLOSE, CTRL_LOGOFF, CTRL_SHUTDOWN.
    request_stop(match ctrl {
        0 => "Ctrl-C",
        1 => "Ctrl-Break",
        2 => "console closed",
        5 => "log off",
        6 => "shutdown",
        _ => "console event",
    });
    if ctrl == 2 {
        // Closing the console ends the process once this returns: give the flush its time.
        std::thread::sleep(Duration::from_secs(4));
    }
    true.into()
}

/// Runs the daemon until it is asked to stop.
pub fn run(opts: DaemonOptions) -> Result<(), String> {
    let (paths, _lock) = match prepare(&opts) {
        Ok(p) => p,
        Err(e) if e.starts_with("another daemon") => {
            log(&e);
            std::process::exit(EXIT_ALREADY_RUNNING);
        }
        Err(e) => return Err(e),
    };
    let (stop_tx, stop_rx) = mpsc::channel::<String>();
    let _ = STOP.set(Mutex::new(stop_tx.clone()));
    unsafe {
        let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(Some(on_console), true);
    }

    let policy = Arc::new(RwLock::new(Policy::default()));
    let mut service = Service::open(ServiceConfig {
        paths: paths.clone(),
        keys: opts.keys,
        host: opts.host.unwrap_or_else(crate::host::host_name),
        flush_every_ms: opts.flush_every_ms,
        watcher: None,
        policy: Some(policy.clone()),
    });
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
    let listener = server::bind(&paths).map_err(|e| e.to_string())?;
    let shutdown_tx = Mutex::new(stop_tx.clone());
    let server = server::serve_with(
        listener,
        &paths,
        tx.clone(),
        Some(Arc::new(move || {
            if let Ok(t) = shutdown_tx.lock() {
                let _ = t.send("shutdown request".into());
            }
        })),
    );

    use kudu_capture::Watcher;
    use kudu_capture_windows::win::{WinOptions, WinWatcher};
    use kudu_watcher::core::Config;
    use kudu_watcher::doc::DocStrings;
    let skip = {
        let policy = policy.clone();
        Arc::new(move |app: &str| {
            kudu_core::privacy::is_browser(app)
                // Fail closed: if the policy can't be read, don't read the window.
                || policy.read().map(|p| p.app_excluded(app)).unwrap_or(true)
        })
    };
    let mut cfg = Config::new(host.clone(), skip, DocStrings::english());
    let tick_tx = Mutex::new(tx.clone());
    cfg.on_tick = Some(Arc::new(move |now| {
        if let Ok(t) = tick_tx.lock() {
            let _ = t.send(Msg::Tick(now));
        }
    }));
    let logoff_tx = Mutex::new(stop_tx.clone());
    let mut watcher = WinWatcher::new(
        cfg,
        WinOptions {
            test_notifications: opts.test_notifications,
            on_logoff: Some(Arc::new(move || {
                if let Ok(t) = logoff_tx.lock() {
                    let _ = t.send("the session is logging off".into());
                }
            })),
            ..WinOptions::default()
        },
    );
    service.set_watcher(Box::new(WinInfo(watcher.status_handle())));
    let handle = service.spawn(rx);
    watcher
        .start(Arc::new(ChannelSink(Mutex::new(tx.clone()))))
        .map_err(|e| e.to_string())?;
    log(format!(
        "{} on {host}; store {}; pipe {}",
        if has_store {
            "recording"
        } else {
            "watching, not recording (no store)"
        },
        paths.db.display(),
        paths.socket.display(),
    ));
    drop(stop_tx);
    let why = stop_rx.recv().unwrap_or_else(|_| "stop".into());
    log(format!("{why}: flushing and stopping"));
    let _ = watcher.stop();
    quit(&tx, handle);
    server.shutdown();
    log("stopped");
    Ok(())
}

/// The daemon without a watcher, console handler or timer, for tests: the test sends signals
/// and ticks itself, as the watcher would, and talks to the real pipe.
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
        let mut service = Service::open(ServiceConfig {
            paths: paths.clone(),
            keys: opts.keys,
            host: opts.host.unwrap_or_else(|| "test-host".into()),
            flush_every_ms: opts.flush_every_ms,
            watcher: None,
            policy: None,
        });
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

    /// Flushes, closes the store and the pipe, as a shutdown request does.
    pub fn shutdown(mut self) {
        if let Some(h) = self.service.take() {
            quit(&self.tx, h);
        }
        if let Some(s) = self.server.take() {
            s.shutdown();
        }
    }
}

// ---------------------------------------------------------------------------------------
// The supervisor: KeepAlive on Windows.

/// How long to wait before starting the daemon again after it died `run_for` after its start,
/// following `failures` quick deaths in a row: at once (a quarter second) after a run of a
/// minute or more, then doubling from 1 s to at most 60 s while it keeps dying within a minute.
pub fn restart_delay(run_for: Duration, failures: u32) -> Duration {
    if run_for >= Duration::from_secs(60) {
        return Duration::from_millis(250);
    }
    let secs = 1u64 << failures.min(6);
    Duration::from_secs(secs.min(60))
}

/// Keeps the log under 1 MB: the old one becomes `daemon.log.1`.
fn rotate(log: &std::path::Path) {
    if std::fs::metadata(log).is_ok_and(|m| m.len() > 1_048_576) {
        let mut old = log.as_os_str().to_owned();
        old.push(".1");
        let _ = std::fs::rename(log, PathBuf::from(old));
    }
}

/// Runs `exe` with `args` (the `daemon` command without `--supervise`) as a child with no
/// window, its output in `log`, and starts it again whenever it dies. Returns when the daemon
/// exits cleanly (exit code 0: a shutdown request, a log off) or finds another daemon on its
/// store.
pub fn supervise(exe: PathBuf, args: Vec<String>, log_path: PathBuf) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut failures = 0u32;
    loop {
        rotate(&log_path);
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("cannot open {}: {e}", log_path.display()))?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let started = Instant::now();
        let child = std::process::Command::new(&exe)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(out)
            .stderr(err)
            .creation_flags(crate::win::CREATE_NO_WINDOW)
            .spawn();
        let status = match child {
            Ok(mut c) => c.wait().map_err(|e| e.to_string())?,
            Err(e) => return Err(format!("cannot start {}: {e}", exe.display())),
        };
        let ran = started.elapsed();
        let code = status.code();
        let note = |line: String| {
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&log_path) {
                use std::io::Write;
                let _ = writeln!(
                    f,
                    "{} supervisor [{}]: {line}",
                    kudu_brand::BIN,
                    std::process::id()
                );
            }
        };
        match code {
            Some(0) => {
                note("the daemon stopped cleanly; the supervisor stops too".into());
                return Ok(());
            }
            Some(EXIT_ALREADY_RUNNING) => {
                note("another daemon owns the store; the supervisor stops".into());
                return Ok(());
            }
            _ => {}
        }
        failures = if ran >= Duration::from_secs(60) {
            0
        } else {
            failures + 1
        };
        let delay = restart_delay(ran, failures.saturating_sub(1));
        note(format!(
            "the daemon died (exit {code:?}) after {:.1} s; starting it again in {:.2} s",
            ran.as_secs_f64(),
            delay.as_secs_f64()
        ));
        std::thread::sleep(delay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crashed_daemon_is_back_within_seconds_and_a_crash_loop_backs_off() {
        // After a normal run, at once.
        assert!(restart_delay(Duration::from_secs(3600), 0) < Duration::from_secs(1));
        // A first quick death: 1 s; then doubling, never past a minute.
        assert_eq!(
            restart_delay(Duration::from_secs(2), 0),
            Duration::from_secs(1)
        );
        assert_eq!(
            restart_delay(Duration::from_secs(2), 1),
            Duration::from_secs(2)
        );
        assert_eq!(
            restart_delay(Duration::from_secs(2), 5),
            Duration::from_secs(32)
        );
        assert_eq!(
            restart_delay(Duration::from_secs(2), 40),
            Duration::from_secs(60)
        );
    }
}
