//! The recorder thread: the only owner of the store while the daemon runs. Everything reaches
//! it as a [`Msg`] on one channel (watcher signals, the 1 s tick, socket requests), so the
//! recorder needs no lock and the order of events is the order they happened.
//!
//! Flushing: every 5 s, and at once on lock, sleep, pause, quit, and before any request that
//! reads data. A crash loses at most the last 5 s.

use crate::paths::Paths;
use crate::proto::{
    BrowserStatus, ProbeEvent, Request, Response, SettingsReport, StatusReport, TabReport,
};
use crate::zone::LocalZone;
use kudu_brand::BIN;
use kudu_capture::{
    BrowserObs, BucketKind, BucketRef, Heartbeat, Observation, Signal, Sink, SystemTransition,
};
use kudu_core::heartbeat::Outcome;
use kudu_core::key::KeyProvider;
use kudu_core::metrics::{self, MetricsConfig};
use kudu_core::model::EventData;
use kudu_core::privacy::{is_extension_page, normalize_app_id, normalize_url, Policy, PAGE_HIDDEN};
use kudu_core::recorder::{self, Recorder};
use kudu_core::store::Store;
use kudu_core::time::DAY_MS;
use kudu_core::Ms;
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;

/// The store setting that keeps the host name stable across renames of the machine.
pub const SETTING_HOST: &str = "host";
/// The metrics config the CLI's `ingest` writes for a fixture store (same key as the CLI).
pub const SETTING_METRICS_CONFIG: &str = "metrics_config";

pub const FLUSH_EVERY_MS: Ms = 5_000;
/// The automatic batch job (I5) starts once the person has been idle this long …
pub const AUTO_IDLE_MS: Ms = 10 * 60_000;
/// … and at most this often.
pub const AUTO_EVERY_MS: Ms = 60 * 60_000;

/// The automatic batch job: the binary's `classify --auto`, started as its own process while
/// the person is away, so the model never runs in the daemon (whose budget doesn't change). The
/// job checks the power itself and exits at once on battery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoJob {
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
}

impl AutoJob {
    /// This binary's `classify --auto` for the store at `paths` (it reaches the store only
    /// through this daemon's socket).
    pub fn for_store(paths: &Paths) -> Option<AutoJob> {
        Some(AutoJob {
            program: std::env::current_exe().ok()?,
            args: vec![
                "--db".into(),
                paths.db.display().to_string(),
                "classify".into(),
                "--auto".into(),
            ],
        })
    }
}

#[derive(Default)]
struct AutoState {
    job: Option<AutoJob>,
    /// Since when the person has been idle (the afk watcher's last change).
    idle_since: Option<Ms>,
    last_try: Option<Ms>,
    child: Option<std::process::Child>,
    started: u64,
}
pub const REOPEN_EVERY_MS: Ms = 60_000;
/// The longest URL and title kept from the extension, in characters.
pub const MAX_TAB_URL: usize = 4_000;
pub const MAX_TAB_TITLE: usize = 1_000;

/// The watcher name of one browser's bucket: its extension. The store tells buckets apart by
/// kind, watcher and host, so each browser has its own (`ext-com.google.chrome`). It carries no
/// product name (docs/BRAND.md).
pub fn browser_watcher(browser: &str) -> String {
    format!("ext-{browser}")
}

/// What the daemon knows of one browser's tab in front (I4). The extension reports only
/// changes; the daemon extends the last tab with its own tick while that browser is in front.
#[derive(Default)]
struct BrowserState {
    /// The last tab described; `None` when the extension said no tab is in front.
    tab: Option<BrowserObs>,
    /// Whether `tab` may be extended: the extension has reported since the browser last left
    /// the front. A browser whose extension is gone (disabled, removed) goes quiet the first
    /// time another app comes to the front, so its page stays hidden rather than stale.
    live: bool,
    session: String,
    seq: u64,
    status: BrowserStatus,
}

fn truncate(mut s: String, max: usize) -> String {
    if let Some((i, _)) = s.char_indices().nth(max) {
        s.truncate(i);
    }
    s
}

pub enum Msg {
    Signal(Signal),
    /// About once a second, from the watcher's timer.
    Tick(Ms),
    Request(Request, Sender<Response>),
    Probe {
        all: bool,
        tx: Sender<ProbeEvent>,
    },
    /// Flush and stop; the reply says it is done.
    Quit(Sender<()>),
}

/// What the watcher can tell the status report, without the daemon knowing the OS.
pub trait WatcherInfo: Send {
    /// `Some(granted)` where the OS needs an Accessibility grant.
    fn accessibility(&self) -> Option<bool>;
    fn idle(&self) -> Option<bool>;
    /// How to grant what is missing, in the OS's own words.
    fn help(&self) -> Option<String>;
    fn status(&self) -> serde_json::Value;
}

pub struct ServiceConfig {
    pub paths: Paths,
    pub keys: Box<dyn KeyProvider + Send>,
    pub host: String,
    pub flush_every_ms: Ms,
    pub watcher: Option<Box<dyn WatcherInfo>>,
    /// A copy of the privacy policy in force, for the watcher: it never reads the window of an
    /// excluded app. Updated whenever the store's exclusions change.
    pub policy: Option<Arc<RwLock<Policy>>>,
}

/// A [`Sink`] that queues watcher signals for the recorder thread.
pub struct ChannelSink(pub Mutex<Sender<Msg>>);

impl Sink for ChannelSink {
    fn send(&self, signal: Signal) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send(Msg::Signal(signal));
        }
    }
}

pub fn now_ms() -> Ms {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as Ms)
        .unwrap_or(0)
}

pub struct Service {
    cfg: ServiceConfig,
    rec: Option<Recorder>,
    store_error: Option<String>,
    last_open_attempt: Ms,
    last_flush: Ms,
    last_flush_wall: Option<Ms>,
    last_retention: Option<Ms>,
    started_ms: Ms,
    signals: u64,
    frontmost: Option<String>,
    probes: Vec<(Sender<ProbeEvent>, bool)>,
    browsers: BTreeMap<String, BrowserState>,
    test_frontmost: Option<String>,
    auto: AutoState,
}

impl Service {
    /// Opens the store (or records why it couldn't) and settles the host name: the one stored
    /// in the database if there is one, so renaming the machine doesn't split its history.
    pub fn open(mut cfg: ServiceConfig) -> Service {
        let now = now_ms();
        let mut s = Service {
            rec: None,
            store_error: None,
            last_open_attempt: now,
            last_flush: now,
            last_flush_wall: None,
            last_retention: None,
            started_ms: now,
            signals: 0,
            frontmost: None,
            probes: Vec::new(),
            browsers: BTreeMap::new(),
            test_frontmost: None,
            auto: AutoState::default(),
            cfg: {
                if cfg.flush_every_ms <= 0 {
                    cfg.flush_every_ms = FLUSH_EVERY_MS;
                }
                cfg
            },
        };
        s.try_open(now);
        s
    }

    pub fn host(&self) -> &str {
        &self.cfg.host
    }

    pub fn store_error(&self) -> Option<&str> {
        self.store_error.as_deref()
    }

    /// Events waiting for the next flush.
    pub fn pending(&self) -> usize {
        self.rec.as_ref().map(|r| r.pending()).unwrap_or(0)
    }

    pub fn set_watcher(&mut self, w: Box<dyn WatcherInfo>) {
        self.cfg.watcher = Some(w);
    }

    /// Tests only (`daemon --test-frontmost`): the app treated as in front for the browser
    /// extension's tab.
    pub fn set_test_frontmost(&mut self, app: Option<String>) {
        self.test_frontmost = app.map(|a| normalize_app_id(&a));
    }

    /// The automatic batch job to start while the person is away (I5); `None`: never.
    pub fn set_auto_job(&mut self, job: Option<AutoJob>) {
        self.auto.job = job;
    }

    /// How many automatic jobs this daemon has started.
    pub fn auto_jobs_started(&self) -> u64 {
        self.auto.started
    }

    /// Starts the automatic job when it is due: idle long enough, not paused, none running,
    /// none tried within the hour. One cheap check a second, and nothing at all while active.
    fn auto_job(&mut self, now: Ms) {
        if let Some(child) = &mut self.auto.child {
            match child.try_wait() {
                Ok(None) => return,
                _ => self.auto.child = None,
            }
        }
        let (Some(job), Some(idle_since)) = (&self.auto.job, self.auto.idle_since) else {
            return;
        };
        if now - idle_since < AUTO_IDLE_MS
            || self.auto.last_try.is_some_and(|t| now - t < AUTO_EVERY_MS)
        {
            return;
        }
        self.auto.last_try = Some(now);
        let Some(rec) = self.rec.as_ref() else { return };
        if rec.paused().is_some() || !crate::contexts::model_enabled(rec.store()).unwrap_or(false) {
            return;
        }
        let mut cmd = std::process::Command::new(&job.program);
        cmd.args(&job.args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        match cmd.spawn() {
            Ok(child) => {
                self.auto.child = Some(child);
                self.auto.started += 1;
            }
            Err(e) => eprintln!("{BIN} daemon: cannot start the classification job: {e}"),
        }
    }

    /// The app in front, as far as the browser extension's tab is concerned.
    fn browser_front(&self) -> Option<String> {
        self.test_frontmost
            .clone()
            .or_else(|| self.frontmost.clone())
    }

    fn mirror_policy(&self) {
        if let (Some(rec), Some(mirror)) = (&self.rec, &self.cfg.policy) {
            if let Ok(mut p) = mirror.write() {
                *p = rec.policy().clone();
            }
        }
    }

    fn try_open(&mut self, now: Ms) {
        self.last_open_attempt = now;
        let opened = Store::open(&self.cfg.paths.db, self.cfg.keys.as_ref())
            .and_then(Recorder::new)
            .and_then(|rec| {
                match rec.store().setting::<String>(SETTING_HOST)? {
                    Some(h) if !h.is_empty() => self.cfg.host = h,
                    _ => rec.store().set_setting(SETTING_HOST, &self.cfg.host)?,
                }
                Ok(rec)
            });
        match opened {
            Ok(rec) => {
                if self.store_error.take().is_some() {
                    eprintln!("{BIN} daemon: the store is open now; recording");
                }
                self.rec = Some(rec);
                self.mirror_policy();
                self.retention(now);
            }
            Err(e) => {
                let msg = e.to_string();
                if self.store_error.as_deref() != Some(msg.as_str()) {
                    eprintln!("{BIN} daemon: cannot open the store, nothing is recorded: {msg}");
                }
                self.store_error = Some(msg);
            }
        }
    }

    fn retention(&mut self, now: Ms) {
        let Some(rec) = self.rec.as_mut() else { return };
        match rec.apply_retention(now) {
            Ok(_) => self.last_retention = Some(now),
            Err(e) => eprintln!("{BIN} daemon: retention failed: {e}"),
        }
    }

    fn flush(&mut self, now: Ms) {
        self.last_flush = now;
        let Some(rec) = self.rec.as_mut() else { return };
        match rec.flush() {
            Ok(_) => self.last_flush_wall = Some(now),
            // The batch stays queued; the next flush retries it.
            Err(e) => eprintln!("{BIN} daemon: flush failed (kept in memory): {e}"),
        }
    }

    /// Runs on its own thread until `Quit` or until every sender is gone.
    pub fn spawn(self, rx: Receiver<Msg>) -> JoinHandle<()> {
        std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || self.run(rx))
            .expect("spawn the recorder thread")
    }

    fn run(mut self, rx: Receiver<Msg>) {
        while let Ok(msg) = rx.recv() {
            if let Some(done) = self.handle(msg) {
                let _ = done.send(());
                return;
            }
        }
        // Every sender is gone: flush what is left.
        self.flush(now_ms());
    }

    /// Handles one message; returns the reply channel when it was `Quit`.
    pub fn handle(&mut self, msg: Msg) -> Option<Sender<()>> {
        match msg {
            Msg::Signal(s) => self.signal(s),
            Msg::Tick(now) => self.tick(now),
            Msg::Request(req, reply) => {
                let resp = self.request(req);
                let _ = reply.send(resp);
            }
            Msg::Probe { all, tx } => self.probes.push((tx, all)),
            Msg::Quit(done) => {
                self.flush(now_ms());
                if let Some(rec) = self.rec.take() {
                    if let Err(e) = rec.into_store() {
                        eprintln!("{BIN} daemon: final flush failed: {e}");
                    }
                }
                return Some(done);
            }
        }
        None
    }

    fn tick(&mut self, now: Ms) {
        if self.rec.is_none() {
            if now - self.last_open_attempt >= REOPEN_EVERY_MS {
                self.try_open(now);
            }
            return;
        }
        if let Some(rec) = self.rec.as_mut() {
            if let Err(e) = rec.tick(now) {
                eprintln!("{BIN} daemon: tick failed: {e}");
            }
        }
        // The browser in front keeps its last tab for this second too.
        if let Some(front) = self.browser_front() {
            self.extend_tab(&front, now);
        }
        if now - self.last_flush >= self.cfg.flush_every_ms {
            self.flush(now);
        }
        if self.last_retention.is_none_or(|t| now - t >= DAY_MS) {
            self.retention(now);
        }
        self.auto_job(now);
    }

    fn signal(&mut self, s: Signal) {
        self.signals += 1;
        let Some(rec) = self.rec.as_mut() else {
            // No store: nothing can be recorded, and nothing is kept in memory either.
            return;
        };
        if let Signal::Heartbeat(Heartbeat {
            ts,
            obs: Observation::Afk { status },
            ..
        }) = &s
        {
            match status {
                kudu_capture::AfkObs::Idle => {
                    self.auto.idle_since.get_or_insert(*ts);
                }
                kudu_capture::AfkObs::Active => self.auto.idle_since = None,
            }
        }
        match &s {
            Signal::Heartbeat(hb) => match rec.heartbeat_traced(hb) {
                Ok((outcome, data)) => {
                    if hb.bucket.kind == BucketKind::App {
                        if let Some(d) = &data {
                            let front = match d {
                                EventData::App { app_id, .. } => app_id.clone(),
                                _ => "excluded".into(),
                            };
                            self.set_frontmost(front);
                        }
                    }
                    self.probe_heartbeat(hb.bucket.kind, hb.ts, outcome, data);
                }
                Err(e) => eprintln!("{BIN} daemon: heartbeat refused: {e}"),
            },
            Signal::System(sys) => {
                if let Err(e) = rec.system(sys) {
                    eprintln!("{BIN} daemon: system signal refused: {e}");
                }
                let (name, flush_now) = match sys.transition {
                    SystemTransition::Lock => ("lock", true),
                    SystemTransition::Unlock => ("unlock", false),
                    SystemTransition::Sleep => ("sleep", true),
                    SystemTransition::Wake => ("wake", false),
                    SystemTransition::ClockJump { .. } => ("clock_jump", false),
                };
                let text = match sys.transition {
                    SystemTransition::ClockJump { delta_ms } => {
                        format!("clock jumped {:+.1} s", delta_ms as f64 / 1000.0)
                    }
                    _ => name.to_string(),
                };
                self.send_probe(
                    ProbeEvent {
                        ts: sys.ts,
                        kind: "system".into(),
                        outcome: name.into(),
                        data: None,
                        text,
                    },
                    true,
                );
                if flush_now {
                    self.flush(now_ms());
                }
            }
        }
    }

    fn probe_heartbeat(
        &mut self,
        kind: BucketKind,
        ts: Ms,
        outcome: Outcome,
        data: Option<EventData>,
    ) {
        if self.probes.is_empty() {
            return;
        }
        let (name, change) = match outcome {
            Outcome::Started => ("started", true),
            Outcome::Changed => ("changed", true),
            Outcome::Gap => ("gap", true),
            Outcome::ClockBack => ("clock_back", true),
            Outcome::Extended => ("extended", false),
            Outcome::Dropped => ("dropped", false),
        };
        let text = data.as_ref().map(describe).unwrap_or_else(|| "-".into());
        self.send_probe(
            ProbeEvent {
                ts,
                kind: kind.as_str().into(),
                outcome: name.into(),
                data,
                text,
            },
            change,
        );
    }

    fn send_probe(&mut self, ev: ProbeEvent, change: bool) {
        self.probes
            .retain(|(tx, all)| !(change || *all) || tx.send(ev.clone()).is_ok());
    }

    /// The app in front changed: a browser that left it stops being extended until its
    /// extension reports again.
    fn set_frontmost(&mut self, front: String) {
        if self.frontmost.as_deref() != Some(front.as_str()) {
            if let Some(st) = self
                .frontmost
                .as_deref()
                .and_then(|old| self.browsers.get_mut(old))
            {
                st.live = false;
            }
        }
        self.frontmost = Some(front);
    }

    /// Sends a heartbeat for `browser`'s last tab at `now`, if the extension has described one
    /// since the browser came to the front.
    fn extend_tab(&mut self, browser: &str, now: Ms) {
        let Some(obs) = self
            .browsers
            .get(browser)
            .filter(|st| st.live)
            .and_then(|st| st.tab.clone())
        else {
            return;
        };
        let bucket = BucketRef::browser(browser_watcher(browser), self.cfg.host.clone(), browser);
        self.signal(Signal::Heartbeat(Heartbeat {
            bucket,
            ts: now,
            obs: Observation::Browser(obs),
        }));
    }

    /// A report from a browser's extension, through the native-messaging host.
    fn browser_tab(
        &mut self,
        now: Ms,
        browser: String,
        session: String,
        seq: u64,
        tab: Option<TabReport>,
    ) -> Response {
        let Some(rec) = self.rec.as_ref() else {
            return Response::err(format!(
                "the store is not open: {}",
                self.store_error.as_deref().unwrap_or("unknown error")
            ));
        };
        let browser = normalize_app_id(&browser);
        if browser.is_empty() {
            return Response::err("a tab report names no browser");
        }
        let policy = rec.policy().clone();
        let rules_version = policy.domain_rules_version();
        let st = self.browsers.entry(browser.clone()).or_default();
        st.status.browser = browser.clone();
        if st.session == session && seq <= st.seq {
            // An older message overtaken by a newer one (each comes in its own host process).
            st.status.stale += 1;
            return Response::ok(
                serde_json::json!({ "stale": true, "rules_version": rules_version }),
            );
        }
        st.session = session;
        st.seq = seq;
        st.status.reports += 1;
        st.status.last_report_ms = Some(now);
        st.tab = tab.map(|t| {
            if t.private || t.excluded {
                // Nothing but the flag may come with these: refuse anything else, and keep
                // nothing of it.
                if t.url.is_some() || t.title.is_some() {
                    st.status.refused += 1;
                }
                return BrowserObs {
                    url: String::new(),
                    title: String::new(),
                    private: t.private,
                    excluded: t.excluded,
                };
            }
            let url = truncate(t.url.unwrap_or_default(), MAX_TAB_URL);
            // The extension applies the same exclusions before it sends; the core applies them
            // again to whatever it is given. A page that should have been dropped is counted.
            if normalize_url(&url).is_some_and(|u| {
                is_extension_page(&u.url) || u.host.is_some_and(|h| policy.host_excluded(&h))
            }) {
                st.status.refused += 1;
            }
            BrowserObs {
                url,
                title: truncate(t.title.unwrap_or_default(), MAX_TAB_TITLE),
                private: false,
                excluded: false,
            }
        });
        st.live = true;
        if self.browser_front().as_deref() == Some(browser.as_str()) {
            self.extend_tab(&browser, now);
        }
        Response::ok(serde_json::json!({ "rules_version": rules_version }))
    }

    fn browser_rules(&self) -> Response {
        let Some(rec) = self.rec.as_ref() else {
            return Response::err(format!(
                "the store is not open: {}",
                self.store_error.as_deref().unwrap_or("unknown error")
            ));
        };
        let p = rec.policy();
        Response::ok(serde_json::json!({
            "rules": p.domain_rules(),
            "version": p.domain_rules_version(),
        }))
    }

    fn request(&mut self, req: Request) -> Response {
        let now = now_ms();
        if req.reads_data() {
            self.flush(now);
        }
        let req = match req {
            Request::BrowserTab {
                browser,
                session,
                seq,
                tab,
            } => return self.browser_tab(now, browser, session, seq, tab),
            Request::BrowserRules => return self.browser_rules(),
            other => other,
        };
        if let Request::Status = req {
            return Response::ok(self.status(now));
        }
        if let Request::Wipe = req {
            return self.wipe(now);
        }
        if let Request::Shutdown = req {
            // Only a server that can stop the process answers it (Windows); elsewhere a signal
            // stops the daemon.
            return Response::err("shutdown is not supported here; stop the login item instead");
        }
        let Some(rec) = self.rec.as_mut() else {
            return Response::err(format!(
                "the store is not open: {}",
                self.store_error.as_deref().unwrap_or("unknown error")
            ));
        };
        let host = self.cfg.host.clone();
        let result: kudu_core::Result<serde_json::Value> = (|| {
            Ok(match req {
                Request::Status
                | Request::Wipe
                | Request::Shutdown
                | Request::Probe { .. }
                | Request::BrowserTab { .. }
                | Request::BrowserRules => {
                    unreachable!()
                }
                Request::Pause { minutes } => {
                    let until = minutes.map(|m| now + m as Ms * 60_000);
                    rec.pause(now, until)?;
                    serde_json::json!({ "paused": rec.paused() })
                }
                Request::Resume => {
                    rec.resume(now)?;
                    serde_json::json!({ "paused": rec.paused() })
                }
                Request::Delete { from_ms, to_ms } => {
                    let r = rec.delete_range(from_ms, to_ms, now)?;
                    serde_json::json!({ "deleted": r.deleted, "trimmed": r.trimmed, "split": r.split })
                }
                Request::Flush => serde_json::json!({ "pending": rec.pending() }),
                Request::Metrics {
                    from_ms,
                    to_ms,
                    host: h,
                } => {
                    let cfg: MetricsConfig = rec
                        .store()
                        .setting(SETTING_METRICS_CONFIG)?
                        .unwrap_or_default();
                    let m = metrics::compute(
                        rec.store(),
                        h.as_deref().unwrap_or(&host),
                        from_ms,
                        to_ms,
                        &cfg,
                        &LocalZone,
                    )?;
                    serde_json::to_value(m).map_err(|e| kudu_core::Error::Invalid(e.to_string()))?
                }
                Request::Timeline {
                    from_ms,
                    to_ms,
                    host: h,
                } => {
                    let segs = metrics::timeline(
                        rec.store(),
                        h.as_deref().unwrap_or(&host),
                        from_ms,
                        to_ms,
                    )?;
                    serde_json::to_value(segs)
                        .map_err(|e| kudu_core::Error::Invalid(e.to_string()))?
                }
                Request::Export => {
                    let mut buf = Vec::new();
                    rec.store().export_json(&mut buf)?;
                    serde_json::from_slice(&buf)
                        .map_err(|e| kudu_core::Error::Invalid(e.to_string()))?
                }
                Request::Exclude { apps, domains } => {
                    rec.set_user_exclusions(&apps, &domains, now)?;
                    serde_json::json!({ "excluded_apps": apps, "excluded_domains": domains })
                }
                Request::Retention { days } => {
                    rec.set_retention_days(days)?;
                    serde_json::json!({ "retention_days": days })
                }
                Request::Prune => match rec.apply_retention(now)? {
                    Some(r) => {
                        serde_json::json!({ "deleted": r.deleted, "trimmed": r.trimmed, "split": r.split })
                    }
                    None => serde_json::json!({ "retention": null }),
                },
                Request::Settings => serde_json::to_value(settings(rec)?)
                    .map_err(|e| kudu_core::Error::Invalid(e.to_string()))?,
                Request::Contexts(r) => crate::contexts::handle(rec.store_mut(), &host, r)?,
            })
        })();
        self.mirror_policy();
        match result {
            Ok(v) => Response::ok(v),
            Err(e) => Response::err(e),
        }
    }

    fn wipe(&mut self, now: Ms) -> Response {
        let removed = match self.rec.take() {
            Some(rec) => rec
                .into_store()
                .and_then(|store| store.wipe(self.cfg.keys.as_ref())),
            None => kudu_core::store::wipe(&self.cfg.paths.db, self.cfg.keys.as_ref()),
        };
        if let Err(e) = removed {
            self.try_open(now);
            return Response::err(e);
        }
        self.frontmost = None;
        // Recording goes on, into an empty store with a new key.
        self.try_open(now);
        Response::ok(serde_json::json!({ "wiped": true, "key_store": self.cfg.keys.describe() }))
    }

    fn status(&self, now: Ms) -> StatusReport {
        let (locked, asleep) = self
            .rec
            .as_ref()
            .map(|r| r.host_state())
            .unwrap_or_default();
        let paused = self.rec.as_ref().and_then(|r| r.paused());
        let events = self.rec.as_ref().and_then(|r| {
            r.store()
                .connection()
                .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
                .ok()
        });
        let stats = self.rec.as_ref().map(|r| (r.stats, r.engine_stats()));
        let w = self.cfg.watcher.as_ref();
        StatusReport {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            started_ms: self.started_ms,
            now_ms: now,
            db: self.cfg.paths.db.display().to_string(),
            socket: Some(self.cfg.paths.socket.display().to_string()),
            key_store: self.cfg.keys.describe(),
            store_error: self.store_error.clone(),
            sqlcipher: self
                .rec
                .as_ref()
                .and_then(|r| r.store().cipher_version().ok()),
            host: self.cfg.host.clone(),
            recording: self.rec.is_some() && paused.is_none() && !locked && !asleep,
            paused,
            locked,
            asleep,
            idle: w.and_then(|w| w.idle()),
            accessibility: w.and_then(|w| w.accessibility()),
            accessibility_help: w.and_then(|w| w.help()),
            frontmost: self.frontmost.clone(),
            events_stored: events,
            pending: self.rec.as_ref().map(|r| r.pending()).unwrap_or(0),
            signals: self.signals,
            flushes: stats.map(|s| s.0.flushes).unwrap_or(0),
            rows_written: stats.map(|s| s.0.rows_written).unwrap_or(0),
            pages_written: self
                .rec
                .as_ref()
                .map(|r| r.store().pages_written())
                .unwrap_or(0),
            last_flush_ms: self.last_flush_wall,
            dropped_paused: stats.map(|s| s.0.dropped_paused).unwrap_or(0),
            dropped_locked: stats.map(|s| s.1.dropped_locked).unwrap_or(0),
            last_retention_ms: self.last_retention,
            watcher: w.map(|w| w.status()),
            browsers: self
                .browsers
                .iter()
                .map(|(b, st)| BrowserStatus {
                    in_front: self.browser_front().as_deref() == Some(b.as_str())
                        && st.live
                        && st.tab.is_some(),
                    ..st.status.clone()
                })
                .collect(),
        }
    }
}

fn settings(rec: &Recorder) -> kudu_core::Result<SettingsReport> {
    let store = rec.store();
    Ok(SettingsReport {
        excluded_apps: store
            .setting(recorder::SETTING_EXCLUDED_APPS)?
            .unwrap_or_default(),
        excluded_domains: store
            .setting(recorder::SETTING_EXCLUDED_DOMAINS)?
            .unwrap_or_default(),
        retention_days: store.setting(recorder::SETTING_RETENTION_DAYS)?,
        paused: rec.paused(),
    })
}

/// One line for people: what an event holds, after the privacy rules.
pub fn describe(d: &EventData) -> String {
    match d {
        EventData::App { app_id, app_name } => format!("{app_name} ({app_id})"),
        EventData::Window {
            app_id,
            title,
            doc,
            edited,
            untitled,
            ..
        } => {
            let mut s =
                if title.is_empty() && doc.is_none() && kudu_core::privacy::is_browser(app_id) {
                    format!("{app_id} \u{2014} {PAGE_HIDDEN}")
                } else {
                    format!("{title:?}")
                };
            if let Some(doc) = doc {
                s.push_str(&format!(" doc {doc}"));
            }
            if *edited {
                s.push_str(" [edited]");
            }
            if *untitled {
                s.push_str(" [untitled]");
            }
            s
        }
        EventData::Afk { idle } => if *idle { "idle" } else { "active" }.into(),
        EventData::Browser { url, title, .. } => format!("tab {title:?} {url}"),
        EventData::Locked => "locked".into(),
        EventData::Asleep => "asleep".into(),
        EventData::ClockJump { delta_ms } => format!("clock jump {delta_ms} ms"),
        EventData::Excluded => "excluded".into(),
    }
}

/// Builds a sender/receiver pair and a sink that feeds it.
pub fn channel() -> (Sender<Msg>, Receiver<Msg>) {
    mpsc::channel()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kudu_capture::{AppObs, BucketRef, Heartbeat, Observation, SystemSignal};
    use kudu_core::key::MemoryKeyProvider;

    fn service(dir: &std::path::Path) -> Service {
        Service::open(ServiceConfig {
            paths: Paths::for_db(&dir.join(kudu_brand::DB_FILE)),
            keys: Box::new(MemoryKeyProvider::new()),
            host: "h".into(),
            flush_every_ms: FLUSH_EVERY_MS,
            watcher: None,
            policy: None,
        })
    }

    fn app(ts: Ms, id: &str) -> Msg {
        Msg::Signal(Signal::Heartbeat(Heartbeat {
            bucket: BucketRef::new(BucketKind::App, "w", "h"),
            ts,
            obs: Observation::App(AppObs {
                app_id: id.into(),
                app_name: id.into(),
            }),
        }))
    }

    fn sys(ts: Ms, transition: SystemTransition) -> Msg {
        Msg::Signal(Signal::System(SystemSignal {
            bucket: BucketRef::new(BucketKind::System, "w", "h"),
            ts,
            transition,
        }))
    }

    fn ask(s: &mut Service, req: Request) -> Response {
        let (tx, rx) = mpsc::channel();
        s.handle(Msg::Request(req, tx));
        rx.recv().unwrap()
    }

    #[test]
    fn flushes_every_five_seconds_and_at_once_on_lock_sleep_pause_and_reads() {
        let t = tempfile::tempdir().unwrap();
        let mut s = service(t.path());
        assert!(s.store_error().is_none());
        let base = s.last_flush;
        s.handle(app(base, "a"));
        assert_eq!(s.pending(), 1);
        s.handle(Msg::Tick(base + 4_999));
        assert!(s.pending() > 0, "no flush before 5 s");
        s.handle(Msg::Tick(base + 5_000));
        assert_eq!(s.pending(), 0, "a flush at 5 s");
        s.handle(app(base + 6_000, "b"));
        assert!(s.pending() > 0);
        s.handle(sys(base + 6_500, SystemTransition::Lock));
        assert_eq!(s.pending(), 0, "lock flushes at once");
        s.handle(sys(base + 7_000, SystemTransition::Unlock));
        s.handle(app(base + 7_000, "c"));
        assert!(s.pending() > 0);
        s.handle(sys(base + 7_500, SystemTransition::Sleep));
        assert_eq!(s.pending(), 0, "sleep flushes at once");
        s.handle(sys(base + 8_000, SystemTransition::Wake));
        s.handle(app(base + 8_000, "d"));
        assert!(s.pending() > 0);
        assert!(ask(&mut s, Request::Settings).ok);
        assert!(
            s.pending() > 0,
            "a request that reads no events doesn't flush"
        );
        assert!(
            ask(
                &mut s,
                Request::Timeline {
                    from_ms: 0,
                    to_ms: base + 9_000,
                    host: None
                }
            )
            .ok
        );
        assert_eq!(s.pending(), 0, "a request that reads data flushes first");
        s.handle(app(base + 9_000, "e"));
        assert!(ask(&mut s, Request::Pause { minutes: None }).ok);
        assert_eq!(s.pending(), 0, "pause flushes");
        // Quit flushes and closes.
        assert!(ask(&mut s, Request::Resume).ok);
        s.handle(app(base + 10_000, "f"));
        let (tx, rx) = mpsc::channel();
        assert!(s.handle(Msg::Quit(tx)).is_some());
        drop(rx);
        assert_eq!(s.pending(), 0);
    }

    #[cfg(unix)]
    fn afk(ts: Ms, status: kudu_capture::AfkObs) -> Msg {
        Msg::Signal(Signal::Heartbeat(Heartbeat {
            bucket: BucketRef::new(BucketKind::Afk, "w", "h"),
            ts,
            obs: Observation::Afk { status },
        }))
    }

    #[cfg(unix)]
    #[test]
    fn the_automatic_job_starts_after_ten_idle_minutes_at_most_hourly_never_paused() {
        use kudu_capture::AfkObs;
        let t = tempfile::tempdir().unwrap();
        let ran = t.path().join("ran");
        let mut s = service(t.path());
        s.set_auto_job(Some(AutoJob {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("echo x >> '{}'", ran.display())],
        }));
        let runs = |s: &mut Service| {
            // Let a started job finish before counting.
            if let Some(c) = s.auto.child.as_mut() {
                let _ = c.wait();
            }
            std::fs::read_to_string(&ran)
                .map(|x| x.lines().count())
                .unwrap_or(0)
        };
        let t0 = 1_000_000;
        s.handle(Msg::Tick(t0));
        s.handle(afk(t0, AfkObs::Active));
        s.handle(Msg::Tick(t0 + AUTO_IDLE_MS + 1));
        assert_eq!(runs(&mut s), 0, "never while active");
        s.handle(afk(t0 + 1, AfkObs::Idle));
        s.handle(Msg::Tick(t0 + AUTO_IDLE_MS - 1));
        assert_eq!(runs(&mut s), 0, "not before ten idle minutes");
        s.handle(Msg::Tick(t0 + 1 + AUTO_IDLE_MS));
        assert_eq!(runs(&mut s), 1, "once idle long enough");
        assert_eq!(s.auto_jobs_started(), 1);
        s.handle(Msg::Tick(t0 + 1 + AUTO_IDLE_MS + 30 * 60_000));
        assert_eq!(runs(&mut s), 1, "at most hourly");
        // Back, then away again an hour later: one more, once idle ten minutes again.
        s.handle(afk(t0 + 2 * AUTO_EVERY_MS, AfkObs::Active));
        s.handle(afk(t0 + 2 * AUTO_EVERY_MS + 1, AfkObs::Idle));
        s.handle(Msg::Tick(t0 + 2 * AUTO_EVERY_MS + 5 * 60_000));
        assert_eq!(runs(&mut s), 1, "coming back starts the idle clock again");
        s.handle(Msg::Tick(t0 + 2 * AUTO_EVERY_MS + 1 + AUTO_IDLE_MS));
        assert_eq!(runs(&mut s), 2);
        // Paused: never.
        assert!(ask(&mut s, Request::Pause { minutes: None }).ok);
        s.handle(Msg::Tick(t0 + 4 * AUTO_EVERY_MS));
        assert_eq!(runs(&mut s), 2, "never while paused");
        assert!(ask(&mut s, Request::Resume).ok);
        // The model turned off: never.
        assert!(
            ask(
                &mut s,
                Request::Contexts(crate::contexts::ContextsRequest::Model {
                    enabled: Some(false)
                })
            )
            .ok
        );
        s.handle(Msg::Tick(t0 + 6 * AUTO_EVERY_MS));
        assert_eq!(runs(&mut s), 2, "never with the model off");
    }

    #[test]
    fn a_store_that_cannot_open_records_nothing_and_says_why() {
        let t = tempfile::tempdir().unwrap();
        // A database whose key is gone is refused (never overwritten with a new key).
        {
            let mut s = service(t.path());
            s.handle(app(1, "a"));
            let (tx, _rx) = mpsc::channel();
            s.handle(Msg::Quit(tx));
        }
        let mut s = service(t.path()); // a fresh MemoryKeyProvider: no key
        let err = s.store_error().expect("refused").to_string();
        assert!(!err.is_empty());
        s.handle(app(2, "b"));
        assert_eq!(s.pending(), 0);
        let r = ask(&mut s, Request::Status);
        let st: StatusReport = serde_json::from_value(r.data.unwrap()).unwrap();
        assert_eq!(st.store_error.as_deref(), Some(err.as_str()));
        assert!(!st.recording);
        assert!(!ask(&mut s, Request::Export).ok);
    }
}
