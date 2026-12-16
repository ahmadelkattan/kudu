//! The model's sidecar and its batch job (I5): it exits after every job, an item seen twice is
//! asked about once, it has no network and writes no file, and what it is shown holds nothing a
//! planted secret could reach. The real model isn't needed: `fake-sidecar` speaks the same
//! protocol (`persona_model.rs` runs the real one).

use kudu_classify::job;
use kudu_classify::model::{self, Sidecar};
use kudu_classify::persona;
use kudu_core::capture::{
    AppObs, BucketKind, BucketRef, Heartbeat, Observation, Signal, WindowObs,
};
use kudu_core::contexts::{NoRepos, RuleKind, RuleSource};
use kudu_core::key::Key;
use kudu_core::metrics;
use kudu_core::recorder::Recorder;
use kudu_core::store::Store;
use kudu_core::tools::Registry;
use kudu_core::Ms;
use kudu_fixtures::PersonaId;
use std::path::{Path, PathBuf};

const HOST: &str = "test-host";

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_fake-sidecar"))
}

/// The fake sidecar in the real sandbox; or, to keep a log of what it is asked, outside it (the
/// sandbox forbids writing that file).
fn start(log: Option<&Path>) -> Sidecar {
    let cmd = match log {
        None => model::sandboxed(&fake(), &[]),
        Some(l) => {
            let mut c = std::process::Command::new(fake());
            c.env("FAKE_SIDECAR_LOG", l);
            c
        }
    };
    Sidecar::start(cmd).unwrap()
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // Signal 0 only checks; ESRCH means no such process.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

#[cfg(unix)]
#[test]
fn the_sidecar_exits_after_every_job() {
    for _ in 0..3 {
        let mut s = start(None);
        let pid = s.pid();
        assert!(alive(pid));
        s.prefix("<|im_start|>system\nx").unwrap();
        let steps = vec![model::Step {
            cue: "Activity:".into(),
            choices: vec!["coding".into(), "writing".into()],
        }];
        assert_eq!(
            s.item(0, "writing a report", &steps).unwrap()[0].0,
            "writing"
        );
        let stats = s.finish().unwrap();
        assert_eq!(stats.pid, pid);
        assert!(!alive(pid), "the sidecar is gone once the job ends");
        assert!(stats.peak_rss_bytes.is_some_and(|b| b > 0));
    }
    // A job that fails kills it too.
    let s = start(None);
    let pid = s.pid();
    let r = job::ask(s, &[q()], &[], &[], Registry::builtin(), &mut || true);
    assert!(r.is_ok());
    assert!(!alive(pid));
}

#[cfg(unix)]
fn q() -> model::Query {
    model::Query {
        item: kudu_core::contexts::Item {
            app: "com.apple.preview".into(),
            doc: Some("/u/a/x.pdf".into()),
            domain: None,
            title: Some("x.pdf".into()),
        },
        titles: vec![],
        known_context: None,
        ask_context: false,
        ask_activity: true,
    }
}

fn hb(ts: Ms, kind: BucketKind, obs: Observation) -> Signal {
    Signal::Heartbeat(Heartbeat {
        bucket: BucketRef::new(kind, format!("t-{}", kind.as_str()), HOST),
        ts,
        obs,
    })
}

/// `secs` seconds in `app` on the document `path`, one heartbeat a second.
fn work(rec: &mut Recorder, from: Ms, secs: i64, app: &str, title: &str, path: &str) -> Ms {
    for i in 0..=secs {
        let ts = from + i * 1000;
        rec.signal(&hb(
            ts,
            BucketKind::App,
            Observation::App(AppObs {
                app_id: app.into(),
                app_name: app.into(),
            }),
        ))
        .unwrap();
        rec.signal(&hb(
            ts,
            BucketKind::Window,
            Observation::Window(WindowObs {
                app_id: app.into(),
                title: title.into(),
                path: Some(path.into()),
                url: None,
                edited: false,
                untitled: false,
                private: false,
            }),
        ))
        .unwrap();
    }
    from + secs * 1000
}

#[test]
fn a_title_seen_twice_calls_the_model_once() {
    let dir = tempfile::tempdir().unwrap();
    let key = Key::generate().unwrap();
    let mut rec =
        Recorder::new(Store::open_with_key(&dir.path().join("s.db"), &key).unwrap()).unwrap();
    let t0: Ms = 1_791_000_000_000;
    let t = work(
        &mut rec,
        t0,
        300,
        "com.apple.preview",
        "report.pdf",
        "/u/a/report.pdf",
    );
    let t = work(
        &mut rec,
        t,
        300,
        "com.apple.textedit",
        "notes.txt",
        "/u/a/notes.txt",
    );
    let t = work(
        &mut rec,
        t,
        300,
        "com.apple.preview",
        "report.pdf",
        "/u/a/report.pdf",
    );
    rec.flush().unwrap();
    let mut store = rec.into_store().unwrap();
    let id = store.create_context("Reports", None, None).unwrap();
    store
        .add_rule(
            RuleKind::DocPrefix,
            "/elsewhere",
            Some(id),
            None,
            RuleSource::User,
        )
        .unwrap();
    let segs = metrics::timeline(&store, HOST, t0, t + 1000).unwrap();
    let classified = store.classify(&segs, &NoRepos).unwrap();
    assert_eq!(classified.len(), 3, "three stretches, two on one item");
    let contexts = store.contexts().unwrap();
    let queries = job::queries(&classified, &contexts);
    assert_eq!(queries.len(), 2, "the PDF is asked about once");

    let log = dir.path().join("asked.jsonl");
    let (answers, report) = job::ask(
        start(Some(&log)),
        &queries,
        &contexts,
        &store.rules().unwrap(),
        Registry::builtin(),
        &mut || true,
    )
    .unwrap();
    assert_eq!(report.answered, 2);
    let asked = std::fs::read_to_string(&log).unwrap();
    let items = asked
        .lines()
        .filter(|l| l.contains("\"op\":\"item\""))
        .count();
    assert_eq!(items, 2);
    assert_eq!(
        asked.matches("Title: report.pdf").count(),
        1,
        "one call for the PDF"
    );
    store.put_answers(&answers, "fake").unwrap();

    // The next job asks nothing: both items are in the cache, and both PDF stretches use it.
    let again = store.classify(&segs, &NoRepos).unwrap();
    assert!(job::queries(&again, &contexts).is_empty());
    let from_cache = |doc: &str| {
        again
            .iter()
            .filter(|c| c.stretch.item.doc.as_deref() == Some(doc))
            .filter(|c| c.activity_source == kudu_core::contexts::Source::Cache)
            .count()
    };
    assert_eq!(
        from_cache("/u/a/report.pdf"),
        2,
        "both PDF stretches use the one answer"
    );
    assert_eq!(
        from_cache("/u/a/notes.txt"),
        1,
        "a sure answer refines a default"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_sidecar_has_no_network_and_writes_no_file() {
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let curl = move |sandbox: bool| {
        let args: Vec<String> = ["-s", "-m", "3", "-o", "/dev/null", &url]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut cmd = if sandbox {
            model::sandboxed(Path::new("/usr/bin/curl"), &args)
        } else {
            let mut c = std::process::Command::new("/usr/bin/curl");
            c.args(&args);
            c
        };
        cmd.status().unwrap()
    };
    // Inside the sandbox nothing connects, not even to this machine.
    let refused = curl.clone()(true);
    assert!(!refused.success());
    assert!(
        listener.accept().is_err(),
        "no connection reached the listener"
    );
    // The control: the same command outside it connects (the server never answers, so curl
    // times out, but the connection is accepted).
    let _ = std::thread::spawn(move || curl(false));
    let mut accepted = false;
    for _ in 0..50 {
        if listener.accept().is_ok() {
            accepted = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(accepted, "outside the sandbox the connection is made");

    // No file is written inside it.
    let dir = tempfile::tempdir().unwrap();
    let probe = dir.path().join("written");
    let st = model::sandboxed(Path::new("/usr/bin/touch"), &[probe.display().to_string()])
        .status()
        .unwrap();
    assert!(!st.success());
    assert!(!probe.exists());

    // The real sidecar, if built, imports no socket function at all.
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/model/release");
    let bin = real.join(kudu_brand::MODEL_BIN);
    if bin.exists() {
        let out = std::process::Command::new("/usr/bin/nm")
            .arg("-u")
            .arg(&bin)
            .output()
            .unwrap();
        let imports = String::from_utf8_lossy(&out.stdout);
        for f in ["_socket", "_connect", "_getaddrinfo", "_sendto", "_bind"] {
            assert!(
                !imports.lines().any(|l| l.trim() == f),
                "the sidecar imports {f}"
            );
        }
    }
}

#[test]
fn what_the_model_is_shown_holds_no_planted_secret() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = persona::record(PersonaId::MultiHat, &dir.path().join("p.db")).unwrap();
    let log = dir.path().join("asked.jsonl");
    let start = || Ok(start(Some(&log)));
    let out = persona::evaluate(&mut run, Some(&start)).unwrap();
    let job = out.job.expect("the model was asked");
    assert!(job.asked > 0);
    let asked = std::fs::read_to_string(&log).unwrap();
    assert!(!run.week.planted.is_empty());
    for p in &run.week.planted {
        assert!(
            !asked.contains(p.as_str()),
            "planted {p:?} reached the model"
        );
    }
    // What it was shown is what the store holds: the redacted forms.
    assert!(
        asked.contains("[email]"),
        "the stored, redacted Gmail title"
    );
    // The cache keeps hashes and answers, never a title.
    let mut export = Vec::new();
    run.store.export_json(&mut export).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&export).unwrap();
    let answers = serde_json::to_string(&v["model_answers"]).unwrap();
    assert!(v["model_answers"].as_array().is_some_and(|a| !a.is_empty()));
    for title in ["Lecture07", "Algorithms", "Inbox", "Gmail", "pdf", "maya"] {
        assert!(!answers.contains(title), "{title} in the cache");
    }
}
