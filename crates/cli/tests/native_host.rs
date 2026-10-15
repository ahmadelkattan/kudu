//! The real binary as the browser extension's native-messaging host (I4): started with the
//! extension's origin as its first argument, as a browser starts it, it relays one framed
//! message to the daemon and answers. With no daemon it answers "daemon_off" and creates
//! nothing. Also measures what one message costs (a process start, a socket round trip).
#![cfg(unix)]

use kudu_core::key::MemoryKeyProvider;
use kudu_daemon::run::{DaemonOptions, Headless};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

fn frame(json: &str) -> Vec<u8> {
    let mut v = (json.len() as u32).to_ne_bytes().to_vec();
    v.extend_from_slice(json.as_bytes());
    v
}

/// Runs the host once with `messages`; returns its replies.
fn host(db: &Path, origin: &str, messages: &[&str]) -> (Vec<serde_json::Value>, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kudu"))
        .arg(origin)
        .env(kudu_brand::ENV_DB, db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for m in messages {
            stdin.write_all(&frame(m)).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    let mut replies = Vec::new();
    let mut rest = &out.stdout[..];
    while rest.len() >= 4 {
        let len = u32::from_ne_bytes(rest[..4].try_into().unwrap()) as usize;
        replies.push(serde_json::from_slice(&rest[4..4 + len]).unwrap());
        rest = &rest[4 + len..];
    }
    (replies, out.status.code().unwrap_or(-1))
}

fn children_cpu_s() -> f64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut ru) };
    let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
    t(ru.ru_utime) + t(ru.ru_stime)
}

#[test]
fn the_binary_relays_the_extensions_messages_and_never_opens_the_store() {
    let origin = kudu_brand::ACTIVE.extension_origin().unwrap();
    let t = tempfile::tempdir().unwrap();
    let db = t.path().join("data").join(kudu_brand::DB_FILE);

    // No daemon: "daemon_off", and nothing created (no store, no key, no folder).
    let (replies, code) = host(&db, &origin, &[r#"{"type":"rules"}"#]);
    assert_eq!(code, 0);
    assert_eq!(replies[0]["ok"], false);
    assert_eq!(replies[0]["error"], "daemon_off");
    assert!(!t.path().join("data").exists());

    // Another extension's origin: refused before anything is read.
    let (replies, code) = host(
        &db,
        "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/",
        &[r#"{"type":"rules"}"#],
    );
    assert_eq!(code, 1);
    assert_eq!(replies[0]["error"], "origin");

    let d = Headless::start(DaemonOptions {
        db: db.clone(),
        keys: Box::new(MemoryKeyProvider::new()),
        host: Some("h".into()),
        test_notifications: false,
        flush_every_ms: 5_000,
        test_frontmost: None,
    })
    .unwrap();
    // Two messages in one run (a connected port would send several): the rules, then a tab.
    // The tab is refused here only because this test isn't a browser: the host names the
    // browser from the process that started it, never from the message.
    let (replies, code) = host(
        &db,
        &origin,
        &[
            r#"{"type":"rules"}"#,
            r#"{"type":"tab","session":"s","seq":1,"url":"https://a.example/","title":"A","private":false}"#,
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(replies[0]["ok"], true, "{:?}", replies[0]);
    assert!(replies[0]["rules"].as_array().unwrap().len() > 50);
    assert!(replies[0]["version"].is_string());
    assert_eq!(replies[1]["error"], "unknown_browser");

    // What one message costs: a process start and a round trip to the daemon.
    let n = 20;
    let cpu0 = children_cpu_s();
    let t0 = Instant::now();
    for _ in 0..n {
        let (r, _) = host(&db, &origin, &[r#"{"type":"rules"}"#]);
        assert_eq!(r[0]["ok"], true);
    }
    let wall = t0.elapsed().as_secs_f64() / n as f64;
    let cpu = (children_cpu_s() - cpu0) / n as f64;
    println!(
        "native host: {:.1} ms of CPU and {:.1} ms of wall time per message ({} build)",
        cpu * 1e3,
        wall * 1e3,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    d.shutdown();
}
