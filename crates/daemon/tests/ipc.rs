//! The daemon through its real socket (a named pipe on Windows), without an OS watcher: the test
//! sends signals and ticks the way the watcher does. Runs on any Unix and on Windows (CI
//! included).

use kudu_capture::*;
use kudu_core::key::{Key, KeyProvider};
use kudu_core::model::EventData;
use kudu_core::store::Store;
use kudu_daemon::client::Client;
use kudu_daemon::paths::Paths;
use kudu_daemon::proto::{ProbeEvent, Request, StatusReport};
use kudu_daemon::run::{DaemonOptions, Headless};
use std::path::Path;
use std::sync::{Arc, Mutex};

const HOST: &str = "test-host";

/// A key provider the test keeps a handle on, so it can open the store after the daemon stops.
#[derive(Clone)]
struct SharedKey(Arc<Mutex<Option<Key>>>);

impl KeyProvider for SharedKey {
    fn load(&self) -> kudu_core::Result<Option<Key>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn store(&self, key: &Key) -> kudu_core::Result<()> {
        *self.0.lock().unwrap() = Some(key.clone());
        Ok(())
    }
    fn delete(&self) -> kudu_core::Result<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
    fn describe(&self) -> String {
        "shared test key".into()
    }
}

fn start(dir: &Path, flush_every_ms: i64) -> (Headless, SharedKey) {
    let keys = SharedKey(Arc::new(Mutex::new(None)));
    let d = Headless::start(DaemonOptions {
        db: dir.join("data").join(kudu_brand::DB_FILE),
        keys: Box::new(keys.clone()),
        host: Some(HOST.into()),
        test_notifications: false,
        flush_every_ms,
        test_frontmost: None,
    })
    .unwrap();
    (d, keys)
}

fn app(ts: Ms, id: &str) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::new(BucketKind::App, "mac-app", HOST),
        ts,
        obs: Observation::App(AppObs {
            app_id: id.into(),
            app_name: id.into(),
        }),
    })
}

fn window(ts: Ms, id: &str, title: &str) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::new(BucketKind::Window, "mac-window", HOST),
        ts,
        obs: Observation::Window(WindowObs {
            app_id: id.into(),
            title: title.into(),
            path: None,
            url: None,
            edited: false,
            untitled: false,
            private: false,
        }),
    })
}

fn client(paths: &Paths) -> Client {
    Client::connect(paths).unwrap().expect("the daemon answers")
}

fn ok(c: &mut Client, req: Request) -> serde_json::Value {
    let r = c.request(&req).unwrap();
    assert!(r.ok, "{req:?}: {:?}", r.error);
    r.data.unwrap_or_default()
}

fn status(c: &mut Client) -> StatusReport {
    serde_json::from_value(ok(c, Request::Status)).unwrap()
}

/// Every string stored in the events table, read straight from the file.
fn stored_strings(db: &Path, keys: &SharedKey) -> Vec<String> {
    let store = Store::open(db, keys).unwrap();
    store
        .events(HOST, 0, i64::MAX / 2)
        .unwrap()
        .into_iter()
        .flat_map(|e| {
            e.event
                .data
                .strings()
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn the_socket_and_its_directory_are_private_and_a_second_daemon_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let (d, keys) = start(t.path(), 5_000);
    #[cfg(unix)]
    unix_modes(&d.paths);
    #[cfg(windows)]
    pipe_acl(&d.paths);
    // One daemon per store.
    let second = Headless::start(DaemonOptions {
        db: d.paths.db.clone(),
        keys: Box::new(keys),
        host: None,
        test_notifications: false,
        flush_every_ms: 5_000,
        test_frontmost: None,
    });
    // By the store lock itself (on Windows the pipe would refuse a second server too, which
    // must not hide a broken lock).
    match second {
        Ok(_) => panic!("a second daemon on the same store must be refused"),
        Err(e) => assert!(e.contains("already running"), "refused by the lock: {e}"),
    }
    // A request the daemon can't parse gets an error, and the connection still works.
    use std::io::{BufRead, Write};
    #[cfg(unix)]
    let mut raw = std::os::unix::net::UnixStream::connect(&d.paths.socket).unwrap();
    #[cfg(windows)]
    let mut raw = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&d.paths.socket)
        .unwrap();
    raw.write_all(b"{\"cmd\":\"no-such-command\"}\n").unwrap();
    let mut line = String::new();
    std::io::BufReader::new(raw.try_clone().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(line.contains("\"ok\":false"), "{line}");
    drop(raw);
    let mut c = client(&d.paths);
    let st = status(&mut c);
    assert_eq!(st.host, HOST);
    assert!(st.store_error.is_none());
    drop(c);
    let paths = d.paths.clone();
    d.shutdown();
    assert!(
        matches!(Client::connect(&paths), Ok(None)),
        "nothing answers after shutdown"
    );
    #[cfg(unix)]
    assert!(!paths.socket.exists(), "the socket is removed on shutdown");
}

/// Directory 0700, socket 0600.
#[cfg(unix)]
fn unix_modes(paths: &Paths) {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&paths.dir), 0o700, "data directory");
    assert_eq!(mode(&paths.socket), 0o600, "socket");
}

/// The pipe's DACL: this user and SYSTEM, nobody else, inheritance blocked; its owner is this
/// user. Read from the pipe itself, as a client sees it.
#[cfg(windows)]
fn pipe_acl(paths: &Paths) {
    // Nobody else may serve the pipe's name while the daemon does (a squatter, or a second
    // daemon past a broken lock).
    assert!(
        kudu_daemon::server::bind(paths).is_err(),
        "a second server on the same pipe must be refused"
    );
    let c = client(paths);
    let sddl = c.pipe_sddl().unwrap();
    let sid = kudu_daemon::win::user_sid().unwrap();
    // SDDL writes well-known accounts by their alias: the built-in Administrator (RID 500, the
    // CI runner's account) is "LA", not its SID.
    let me = if sid.starts_with("S-1-5-21-") && sid.ends_with("-500") {
        "LA".to_string()
    } else {
        sid
    };
    let dacl = sddl.split("D:").nth(1).expect("a DACL");
    assert!(dacl.starts_with('P'), "inheritance blocked: {sddl}");
    let trustees: Vec<&str> = dacl
        .split(')')
        .filter(|a| a.contains('('))
        .map(|a| a.rsplit(';').next().unwrap())
        .collect();
    assert!(trustees.contains(&me.as_str()), "{sddl}");
    for t in &trustees {
        assert!(*t == me || *t == "SY", "the pipe lets {t} in: {sddl}");
    }
    // An elevated administrator's new objects are owned by the Administrators group (BA), whose
    // members could take ownership anyway; anyone else's are their own.
    assert!(
        sddl.starts_with(&format!("O:{me}")) || sddl.starts_with("O:BA"),
        "owned by this user: {sddl}"
    );
}

#[test]
fn a_pause_through_the_socket_records_nothing() {
    let t = tempfile::tempdir().unwrap();
    let (d, keys) = start(t.path(), 5_000);
    let sink = d.sink();
    let mut c = client(&d.paths);
    let t0: Ms = 1_791_000_000_000;
    for s in 0..10 {
        sink.send(app(t0 + s * 1000, "com.apple.TextEdit"));
    }
    ok(&mut c, Request::Pause { minutes: None });
    for s in 10..20 {
        sink.send(app(t0 + s * 1000, "com.example.PLANTED-WHILE-PAUSED"));
        sink.send(window(
            t0 + s * 1000,
            "com.example.x",
            "PLANTED-PAUSED-title",
        ));
    }
    let st = status(&mut c);
    assert!(st.paused.is_some() && !st.recording);
    assert_eq!(st.dropped_paused, 20);
    ok(&mut c, Request::Resume);
    for s in 20..30 {
        sink.send(app(t0 + s * 1000, "com.apple.Preview"));
    }
    ok(&mut c, Request::Flush);
    d.shutdown();
    let strings = stored_strings(&t.path().join("data").join(kudu_brand::DB_FILE), &keys);
    assert!(strings.iter().any(|s| s == "com.apple.textedit"));
    assert!(
        strings.iter().any(|s| s == "com.apple.preview"),
        "recording resumed"
    );
    assert!(
        strings.iter().all(|s| !s.contains("PLANTED")),
        "nothing from the pause was stored: {strings:?}"
    );
}

#[test]
fn the_probe_shows_what_is_stored_never_the_raw_observation() {
    let t = tempfile::tempdir().unwrap();
    let (d, _keys) = start(t.path(), 5_000);
    let sink = d.sink();
    let mut probe = client(&d.paths);
    let (etx, erx) = std::sync::mpsc::channel::<ProbeEvent>();
    let probe_thread = std::thread::spawn(move || {
        let _ = probe.probe(false, |ev| etx.send(ev).is_ok());
    });
    // Let the subscription land before sending.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let t0: Ms = 1_791_000_000_000;
    sink.send(app(t0, "com.1password.1password"));
    sink.send(window(t0, "com.1password.1password", "Vault PLANTED-PM"));
    sink.send(window(
        t0 + 1000,
        "com.apple.Safari",
        "PLANTED-BANK statement",
    ));
    sink.send(window(
        t0 + 2000,
        "com.apple.TextEdit",
        "notes jane.doe@example.com.txt",
    ));
    let mut got = Vec::new();
    while got.len() < 4 {
        got.push(
            erx.recv_timeout(std::time::Duration::from_secs(10))
                .expect("probe event"),
        );
    }
    let all = serde_json::to_string(&got).unwrap();
    assert!(!all.contains("PLANTED"), "{all}");
    assert!(
        !all.contains("1password"),
        "an excluded app is not named: {all}"
    );
    assert!(!all.contains("jane.doe"), "redacted: {all}");
    assert_eq!(got[0].data, Some(EventData::Excluded));
    assert!(got[2].text.contains("page hidden"), "{:?}", got[2]);
    assert!(got[3].text.contains("[email]"), "{:?}", got[3]);
    d.shutdown();
    let _ = probe_thread.join();
}

#[test]
fn stopping_flushes_and_wipe_starts_an_empty_store_with_a_new_key() {
    let t = tempfile::tempdir().unwrap();
    let (d, keys) = start(t.path(), 3_600_000);
    let sink = d.sink();
    let t0: Ms = 1_791_000_000_000;
    for s in 0..5 {
        sink.send(app(t0 + s * 1000, "com.apple.TextEdit"));
    }
    // No flush has happened yet (the interval is an hour); stopping must write the batch.
    d.shutdown();
    let db = t.path().join("data").join(kudu_brand::DB_FILE);
    assert!(stored_strings(&db, &keys)
        .iter()
        .any(|s| s == "com.apple.textedit"));
    let first_key = keys.load().unwrap().unwrap();

    let (d, keys2) = (
        Headless::start(DaemonOptions {
            db: db.clone(),
            keys: Box::new(keys.clone()),
            host: Some(HOST.into()),
            test_notifications: false,
            flush_every_ms: 5_000,
            test_frontmost: None,
        })
        .unwrap(),
        keys.clone(),
    );
    let mut c = client(&d.paths);
    ok(&mut c, Request::Wipe);
    let new_key = keys2.load().unwrap().expect("a new key");
    assert_ne!(
        new_key, first_key,
        "wipe deletes the key; a new one is made"
    );
    let st = status(&mut c);
    assert_eq!(st.events_stored, Some(0));
    assert!(st.store_error.is_none(), "recording goes on");
    d.shutdown();
}
