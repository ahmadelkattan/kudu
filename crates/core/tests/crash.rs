//! Crash safety: a writer killed mid-batch, a hundred times, on the same database. The store
//! must always reopen, pass both integrity checks, and hold exactly the state of the last
//! acknowledged batch or of the batch in flight: never less, never a partial batch.
//!
//! The child is this test binary itself, re-run with `KUDU_CRASH_DB` set so that only
//! `crash_child` does any work.

use kudu_capture::*;
use kudu_core::heartbeat::{Engine, EngineConfig};
use kudu_core::key::Key;
use kudu_core::model::{Event, EventData};
use kudu_core::privacy::Policy;
use kudu_core::recorder::Recorder;
use kudu_core::store::Store;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const T0: Ms = 1_791_000_000_000;
const ITERATIONS: u64 = 100;
/// Heartbeat pairs (app + window) per flush.
const BATCH: u64 = 25;
const HOST: &str = "crash-host";

/// Iteration `iter` writes heartbeats far from every other iteration's.
fn base(iter: u64) -> Ms {
    T0 + iter as Ms * 100_000_000
}

/// Heartbeat pair `i`: the data changes every 7 heartbeats, so a batch holds inserts and
/// updates in both buckets.
fn pair(iter: u64, i: u64) -> [Heartbeat; 2] {
    let ts = base(iter) + i as Ms * 1000;
    let n = i / 7;
    [
        Heartbeat {
            bucket: BucketRef::new(BucketKind::App, "crash-app", HOST),
            ts,
            obs: Observation::App(AppObs {
                app_id: format!("app.{}", n % 5),
                app_name: "x".into(),
            }),
        },
        Heartbeat {
            bucket: BucketRef::new(BucketKind::Window, "crash-window", HOST),
            ts,
            obs: Observation::Window(WindowObs {
                app_id: format!("app.{}", n % 5),
                title: format!("window {n}"),
                path: None,
                url: None,
                edited: n.is_multiple_of(3),
                untitled: false,
                private: false,
            }),
        },
    ]
}

/// The child writer. Does nothing unless run by `writer_survives_being_killed_mid_batch`.
#[test]
fn crash_child() {
    let Ok(db) = std::env::var(kudu_brand::env_var("CRASH_DB")) else {
        return;
    };
    let key = Key::from_hex(&std::env::var(kudu_brand::env_var("CRASH_KEY")).unwrap()).unwrap();
    let iter: u64 = std::env::var(kudu_brand::env_var("CRASH_ITER"))
        .unwrap()
        .parse()
        .unwrap();
    let mut rec = Recorder::new(Store::open_with_key(db.as_ref(), &key).unwrap()).unwrap();
    let mut out = std::io::stdout().lock();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut i = 0;
    while Instant::now() < deadline {
        for hb in pair(iter, i) {
            rec.heartbeat(&hb).unwrap();
        }
        i += 1;
        if i % BATCH == 0 {
            rec.flush().unwrap();
            writeln!(out, "ACK {i}").unwrap();
            out.flush().unwrap();
        }
    }
}

/// What the store must hold after the first `n` heartbeat pairs of an iteration were flushed.
fn expected(iter: u64, n: u64) -> BTreeMap<BucketKind, Vec<Event>> {
    let policy = Policy::default();
    let mut engine = Engine::new(EngineConfig::default());
    for i in 0..n {
        for hb in pair(iter, i) {
            engine.heartbeat(&hb.bucket, hb.ts, policy.sanitize(&hb.obs));
        }
    }
    let mut by_kind: BTreeMap<BucketKind, Vec<Event>> = BTreeMap::new();
    for (b, ev) in engine.snapshot() {
        by_kind.entry(b.kind).or_default().push(ev);
    }
    by_kind
}

fn stored(store: &Store, iter: u64) -> BTreeMap<BucketKind, Vec<Event>> {
    let buckets = store.buckets(Some(HOST)).unwrap();
    let mut by_kind: BTreeMap<BucketKind, Vec<Event>> = BTreeMap::new();
    for e in store
        .events(HOST, base(iter), base(iter) + 50_000_000)
        .unwrap()
    {
        let kind = buckets.iter().find(|b| b.id == e.bucket_id).unwrap().kind;
        by_kind.entry(kind).or_default().push(e.event);
    }
    by_kind
}

/// A tiny deterministic PRNG for kill timings.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[test]
fn writer_survives_being_killed_mid_batch() {
    if std::env::var(kudu_brand::env_var("CRASH_DB")).is_ok() {
        return; // we are a child
    }
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("crash.db");
    let key = Key::generate().unwrap();
    drop(Store::open_with_key(&db, &key).unwrap());
    let exe = std::env::current_exe().unwrap();
    let mut rng = 0x5eed_u64;
    let mut verified: Vec<(u64, BTreeMap<BucketKind, Vec<Event>>)> = Vec::new();
    let (mut in_flight_landed, mut acks_total) = (0, 0);

    for iter in 0..ITERATIONS {
        let mut child = Command::new(&exe)
            .args(["--exact", "crash_child", "--nocapture", "--test-threads=1"])
            .env(kudu_brand::env_var("CRASH_DB"), &db)
            .env(kudu_brand::env_var("CRASH_KEY"), key.to_hex().as_str())
            .env(kudu_brand::env_var("CRASH_ITER"), iter.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<u64>();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(n) = line.strip_prefix("ACK ") {
                    let _ = tx.send(n.trim().parse().unwrap());
                }
            }
        });
        // Wait for the first acknowledged batch (or not, one time in ten), then a random
        // stretch of the write loop, then kill: most kills land inside a transaction.
        if !next(&mut rng).is_multiple_of(10) {
            rx.recv_timeout(Duration::from_secs(20))
                .expect("child never acknowledged a batch");
        }
        std::thread::sleep(Duration::from_micros(next(&mut rng) % 40_000));
        child.kill().unwrap();
        child.wait().unwrap();
        reader.join().unwrap();
        let last_ack = rx.try_iter().max().unwrap_or(0);
        acks_total += last_ack / BATCH;

        let store = Store::open_with_key(&db, &key)
            .unwrap_or_else(|e| panic!("iteration {iter}: the store did not reopen: {e}"));
        store
            .integrity_check()
            .unwrap_or_else(|e| panic!("iteration {iter}: {e}"));
        let got = stored(&store, iter);
        let acked = expected(iter, last_ack);
        if got == acked {
            verified.push((iter, got));
        } else if got == expected(iter, last_ack + BATCH) {
            in_flight_landed += 1; // committed before the ACK could be printed
            verified.push((iter, got));
        } else {
            let count =
                |m: &BTreeMap<BucketKind, Vec<Event>>| m.values().map(Vec::len).sum::<usize>();
            panic!(
                "iteration {iter}: store holds {} events, matching neither the last acknowledged \
                 batch ({last_ack} heartbeats, {} events) nor the one in flight",
                count(&got),
                count(&acked)
            );
        }
    }

    // Nothing written in an earlier iteration was disturbed by a later crash.
    let store = Store::open_with_key(&db, &key).unwrap();
    for (iter, want) in &verified {
        assert_eq!(
            &stored(&store, *iter),
            want,
            "iteration {iter} changed after later crashes"
        );
    }
    let total: i64 = store
        .connection()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    let windows = store
        .events(HOST, 0, Ms::MAX / 4)
        .unwrap()
        .iter()
        .filter(|e| matches!(e.event.data, EventData::Window { .. }))
        .count();
    eprintln!(
        "crash test: {ITERATIONS} kills, {acks_total} acknowledged batches, {in_flight_landed} \
         in-flight batches landed after the last ACK, {total} events ({windows} windows) intact"
    );
    assert!(
        acks_total > ITERATIONS,
        "the children wrote too little to exercise anything"
    );
}
