//! The browser extension's end-to-end tests (I4): Chrome for Testing with a temporary profile
//! and the extension loaded unpacked, a local web server for planted pages, a small DevTools
//! client, and a test daemon on a scratch store. Never the user's Chrome or profile, never their
//! daemon. Chrome runs headless, so the tests never take the focus.
//!
//! The daemon is the real one in-process ([`Headless`]), with the real socket the native host
//! talks to; the test plays the watcher and says which app is in front (Chrome for Testing,
//! unless a test says otherwise), as the macOS watcher would.

use crate::{now_ms, Scratch};
use kudu_core::capture::{
    AppObs, BucketKind, BucketRef, Heartbeat, Observation, Signal, WindowObs,
};
use kudu_core::key::DevFileKeyProvider;
use kudu_daemon::client::Client;
use kudu_daemon::proto::{Request, StatusReport};
use kudu_daemon::run::{DaemonOptions, Headless};
use kudu_daemon::service::Msg;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Chrome for Testing's bundle id: the app the test says is in front.
pub const CFT: &str = "com.google.chrome.for.testing";
pub const HOST: &str = "e2e-host";

/// Chrome for Testing: `$KUDU_E2E_CHROME`, else the newest one under `target/cft/` that runs on
/// this macOS (`scripts/e2e-browser-macos.sh` downloads it there).
pub fn chrome() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(kudu_brand::env_var("E2E_CHROME")) {
        return Some(PathBuf::from(p));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/cft");
    let mut found: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| {
            e.path()
                .join("chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS")
                .join("Google Chrome for Testing")
        })
        .filter(|p| p.exists())
        .collect();
    found.sort();
    found.pop()
}

pub fn extension_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../extension")
        .canonicalize()
        .unwrap()
}

pub fn extension_id() -> &'static str {
    kudu_brand::ACTIVE.extension_id.expect("a dev extension id")
}

// ---------------------------------------------------------------------------------------------
// A local web server: every path is a page whose title is what the test planted for it.

pub struct Web {
    pub port: u16,
    titles: Arc<Mutex<HashMap<String, String>>>,
    stop: Arc<AtomicBool>,
}

impl Web {
    pub fn start() -> Web {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let titles: Arc<Mutex<HashMap<String, String>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (t, s) = (titles.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let t = t.clone();
                std::thread::spawn(move || serve(conn, &t));
            }
        });
        Web { port, titles, stop }
    }

    /// The page at `path` (any host) will have this title.
    pub fn page(&self, path: &str, title: &str) {
        self.titles
            .lock()
            .unwrap()
            .insert(path.to_string(), title.to_string());
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve(mut conn: TcpStream, titles: &Mutex<HashMap<String, String>>) {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(conn.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    // The headers, to the empty line.
    loop {
        let mut h = String::new();
        match reader.read_line(&mut h) {
            Ok(0) | Err(_) => break,
            Ok(_) if h.trim().is_empty() => break,
            Ok(_) => {}
        }
    }
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let title = titles.lock().unwrap().get(path).cloned();
    let (status, body) = match title {
        Some(t) => (
            "200 OK",
            format!("<!doctype html><html><head><title>{t}</title></head><body>{t}</body></html>"),
        ),
        None => ("404 Not Found", String::new()),
    };
    let _ = write!(
        conn,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
}

// ---------------------------------------------------------------------------------------------
// The test daemon, and the watcher the test plays.

pub struct Daemon {
    pub d: Option<Headless>,
    pub s: Scratch,
    front: Arc<Mutex<Option<String>>>,
    window_title: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    beat: Option<std::thread::JoinHandle<()>>,
}

fn start_headless(s: &Scratch) -> Headless {
    Headless::start(DaemonOptions {
        db: s.db(),
        keys: Box::new(DevFileKeyProvider::new(s.key_file())),
        host: Some(HOST.into()),
        test_notifications: false,
        flush_every_ms: 1_000,
        test_frontmost: None,
    })
    .unwrap()
}

/// One second of the watcher: the app in front and its window (a browser's window title is
/// planted: the core must hide it), and the 1 s tick.
fn beat(tx: &Sender<Msg>, front: &Option<String>, title: &str) {
    let now = now_ms();
    if let Some(app) = front {
        let _ = tx.send(Msg::Signal(Signal::Heartbeat(Heartbeat {
            bucket: BucketRef::new(BucketKind::App, "mac-app", HOST),
            ts: now,
            obs: Observation::App(AppObs {
                app_id: app.clone(),
                app_name: app.clone(),
            }),
        })));
        let _ = tx.send(Msg::Signal(Signal::Heartbeat(Heartbeat {
            bucket: BucketRef::new(BucketKind::Window, "mac-window", HOST),
            ts: now,
            obs: Observation::Window(WindowObs {
                app_id: app.clone(),
                title: title.into(),
                path: None,
                url: None,
                edited: false,
                untitled: false,
                private: false,
            }),
        })));
    }
    let _ = tx.send(Msg::Tick(now));
}

impl Daemon {
    pub fn start(tag: &str) -> Daemon {
        let s = Scratch::new(tag);
        let d = start_headless(&s);
        let mut daemon = Daemon {
            d: Some(d),
            s,
            front: Arc::new(Mutex::new(Some(CFT.to_string()))),
            window_title: Arc::new(Mutex::new("PLANTED-WINDOW-TITLE".to_string())),
            stop: Arc::new(AtomicBool::new(false)),
            beat: None,
        };
        daemon.start_beat();
        daemon
    }

    fn start_beat(&mut self) {
        let tx = self.d.as_ref().unwrap().tx.clone();
        let (front, title, stop) = (
            self.front.clone(),
            self.window_title.clone(),
            self.stop.clone(),
        );
        stop.store(false, Ordering::SeqCst);
        self.beat = Some(std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let f = front.lock().unwrap().clone();
                let t = title.lock().unwrap().clone();
                beat(&tx, &f, &t);
                std::thread::sleep(Duration::from_millis(1000));
            }
        }));
    }

    /// Which app the watcher says is in front (`None`: no app, as while the test sets up).
    pub fn set_front(&self, app: Option<&str>) {
        *self.front.lock().unwrap() = app.map(str::to_string);
    }

    pub fn client(&self) -> Client {
        Client::connect(&self.s.paths())
            .unwrap()
            .expect("the daemon answers")
    }

    pub fn status(&self) -> StatusReport {
        let r = self.client().request(&Request::Status).unwrap();
        serde_json::from_value(r.data.unwrap()).unwrap()
    }

    /// Stops the daemon (it flushes), as when the user quits it.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(b) = self.beat.take() {
            let _ = b.join();
        }
        if let Some(d) = self.d.take() {
            d.shutdown();
        }
    }

    /// Starts it again on the same store.
    pub fn restart(&mut self) {
        assert!(self.d.is_none());
        self.d = Some(start_headless(&self.s));
        self.start_beat();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------------------------
// Chrome for Testing, headless, in a temporary profile.

pub struct Browser {
    child: Child,
    pub profile: PathBuf,
    pub port: u16,
}

pub struct Launch<'a> {
    pub daemon: &'a Daemon,
    pub web: &'a Web,
    pub extension: bool,
}

impl Launch<'_> {
    pub fn store(&self) -> (PathBuf, PathBuf) {
        (self.daemon.s.db(), self.daemon.s.0.join("chrome-profile"))
    }
}

impl Browser {
    pub fn launch(l: Launch) -> Browser {
        let (db, profile) = l.store();
        Browser::launch_for(&db, &profile, l.web, l.extension)
    }

    /// Chrome for Testing whose native host relays to the daemon of the store `db`, in the
    /// profile folder `profile`.
    pub fn launch_for(db: &Path, profile: &Path, web: &Web, extension: bool) -> Browser {
        let chrome = chrome().expect("Chrome for Testing (scripts/e2e-browser-macos.sh)");
        let profile = profile.to_path_buf();
        // The host manifest goes in the profile's own NativeMessagingHosts folder: Chrome reads
        // it there for a profile given with --user-data-dir, so the user's browsers never see it.
        let hosts = profile.join("NativeMessagingHosts");
        std::fs::create_dir_all(&hosts).unwrap();
        let host = kudu_brand::ACTIVE.native_messaging_host();
        std::fs::write(
            hosts.join(kudu_daemon::browsers::manifest_file_name(host)),
            kudu_daemon::browsers::host_manifest(
                host,
                &crate::kudu_bin(),
                &kudu_brand::ACTIVE.extension_origin().unwrap(),
            ),
        )
        .unwrap();
        let port = web.port;
        let mut cmd = Command::new(chrome);
        cmd.arg("--headless=new")
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("--remote-debugging-port=0")
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-background-networking",
                "--disable-component-update",
                "--password-store=basic",
                "--use-mock-keychain",
            ])
            // Every test host name is this machine's web server.
            .arg(format!("--host-resolver-rules=MAP *.planted.test 127.0.0.1:{port},MAP secure.chase.com 127.0.0.1:{port}"))
            .arg("about:blank")
            // The native host it starts relays to the test daemon's store, not the user's.
            .env(kudu_brand::ENV_DB, db)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if extension {
            cmd.arg(format!("--load-extension={}", extension_dir().display()))
                .arg("--disable-features=DisableLoadExtensionCommandLineSwitch");
        }
        // A profile used before still has the last launch's port.
        let file = profile.join("DevToolsActivePort");
        let _ = std::fs::remove_file(&file);
        let child = cmd.spawn().expect("start Chrome for Testing");
        let deadline = Instant::now() + Duration::from_secs(60);
        let port = loop {
            if let Ok(text) = std::fs::read_to_string(&file) {
                if let Some(p) = text.lines().next().and_then(|l| l.trim().parse().ok()) {
                    break p;
                }
            }
            assert!(Instant::now() < deadline, "Chrome for Testing didn't start");
            std::thread::sleep(Duration::from_millis(200));
        };
        Browser {
            child,
            profile,
            port,
        }
    }

    pub fn cdp(&self) -> Cdp {
        Cdp::connect(self.port)
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Its helpers go with it; wait for the profile to be let go.
        std::thread::sleep(Duration::from_millis(500));
    }
}

// ---------------------------------------------------------------------------------------------
// The DevTools protocol, synchronously: one call at a time, events kept as they pass.

fn http_get(port: u16, path: &str) -> Value {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    // Chrome keeps the connection open: read the headers, then exactly the body.
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut r = BufReader::new(s);
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        if h.trim().is_empty() {
            break;
        }
        if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap();
        }
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

pub struct Cdp {
    ws: tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>,
    next: u64,
    pub events: Vec<Value>,
}

impl Cdp {
    pub fn connect(port: u16) -> Cdp {
        let v = http_get(port, "/json/version");
        let url = v["webSocketDebuggerUrl"].as_str().unwrap().to_string();
        let (ws, _) = tungstenite::connect(url).unwrap();
        Cdp {
            ws,
            next: 0,
            events: Vec::new(),
        }
    }

    pub fn call(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = s.into();
        }
        self.ws
            .send(tungstenite::Message::text(msg.to_string()))
            .map_err(|e| e.to_string())?;
        loop {
            let m = self.ws.read().map_err(|e| e.to_string())?;
            let tungstenite::Message::Text(text) = m else {
                continue;
            };
            let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            if v["id"].as_u64() == Some(id) {
                if let Some(e) = v.get("error") {
                    return Err(format!("{method}: {e}"));
                }
                return Ok(v["result"].clone());
            }
            self.events.push(v);
        }
    }

    /// Opens a tab at `url`; it becomes the active tab. Returns its target id.
    pub fn open(&mut self, url: &str) -> String {
        let r = self
            .call("Target.createTarget", json!({ "url": url }), None)
            .unwrap();
        r["targetId"].as_str().unwrap().to_string()
    }

    /// Brings a tab to the front (the extension sees a tab switch).
    pub fn activate(&mut self, target: &str) {
        self.call("Target.activateTarget", json!({ "targetId": target }), None)
            .unwrap();
    }

    pub fn close(&mut self, target: &str) {
        let _ = self.call("Target.closeTarget", json!({ "targetId": target }), None);
    }

    pub fn targets(&mut self) -> Vec<Value> {
        self.call("Target.getTargets", json!({}), None).unwrap()["targetInfos"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    pub fn attach(&mut self, target: &str) -> String {
        let r = self
            .call(
                "Target.attachToTarget",
                json!({ "targetId": target, "flatten": true }),
                None,
            )
            .unwrap();
        r["sessionId"].as_str().unwrap().to_string()
    }

    /// Evaluates `expr` (awaiting a promise) in a session; returns its value.
    pub fn eval(&mut self, session: &str, expr: &str) -> Result<Value, String> {
        let r = self.call(
            "Runtime.evaluate",
            json!({ "expression": expr, "awaitPromise": true, "returnByValue": true }),
            Some(session),
        )?;
        if let Some(e) = r.get("exceptionDetails") {
            return Err(format!("{expr}: {e}"));
        }
        Ok(r["result"]["value"].clone())
    }

    /// The extension's service worker, waited for (it starts when an event wakes it).
    pub fn service_worker(&mut self, limit: Duration) -> Option<String> {
        let prefix = format!("chrome-extension://{}/", extension_id());
        let deadline = Instant::now() + limit;
        loop {
            if let Some(t) = self.targets().into_iter().find(|t| {
                t["type"] == "service_worker"
                    && t["url"].as_str().is_some_and(|u| u.starts_with(&prefix))
            }) {
                return Some(t["targetId"].as_str().unwrap().to_string());
            }
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The extension's own counters (attempts, failures …), read in its service worker.
    pub fn extension_state(&mut self) -> Value {
        let sw = self
            .service_worker(Duration::from_secs(10))
            .expect("the extension's service worker");
        let s = self.attach(&sw);
        let v = self
            .eval(
                &s,
                r#"(async () => {
                    const d = await new Promise((ok, no) => {
                        const o = indexedDB.open("extension-state", 1);
                        o.onsuccess = () => ok(o.result);
                        o.onerror = () => no(o.error);
                    });
                    const v = await new Promise((ok) => {
                        const q = d.transaction("state").objectStore("state").get("state");
                        q.onsuccess = () => ok(q.result || {});
                    });
                    d.close();
                    return { ...v, rules: (v.rules || []).length };
                })()"#,
            )
            .unwrap();
        let _ = self.call("Target.detachFromTarget", json!({ "sessionId": s }), None);
        v
    }

    /// The chrome://extensions page, to read the extension's errors and allow it in incognito
    /// windows, as a person would there (developerPrivate is that page's own API).
    pub fn extensions_page(&mut self) -> String {
        let t = self.open("chrome://extensions/");
        std::thread::sleep(Duration::from_millis(1500));
        let s = self.attach(&t);
        self.eval(
            &s,
            "chrome.developerPrivate.updateProfileConfiguration({ inDeveloperMode: true })",
        )
        .unwrap();
        s
    }

    /// The errors Chrome collected for the extension (what chrome://extensions shows).
    pub fn extension_errors(&mut self, page: &str) -> Value {
        self.eval(
            page,
            &format!(
                "chrome.developerPrivate.getExtensionInfo('{}').then(i => ({{ runtime: i.runtimeErrors, manifest: i.manifestErrors }}))",
                extension_id()
            ),
        )
        .unwrap()
    }

    pub fn allow_incognito(&mut self, page: &str) {
        self.eval(
            page,
            &format!(
                "chrome.developerPrivate.updateExtensionConfiguration({{ extensionId: '{}', incognitoAccess: true }})",
                extension_id()
            ),
        )
        .unwrap();
    }
}

/// Waits for `cond`, polling every 100 ms.
pub fn wait_for(limit: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
