//! The store's promises: encrypted at rest, delete is real, wipe is total, migrations are
//! transactional, pause records nothing.

mod common;

use common::*;
use kudu_capture::{Ms, Signal, SystemTransition};
use kudu_core::key::{DevFileKeyProvider, Key, KeyProvider, MemoryKeyProvider};
use kudu_core::metrics::{self, MetricsConfig};
use kudu_core::model::EventData;
use kudu_core::recorder::Recorder;
use kudu_core::segments::State;
use kudu_core::store::{database_files, wipe, Store, MIGRATIONS};
use kudu_core::time::{FixedOffset, HOUR_MS, MINUTE_MS};
use kudu_core::Error;
use std::path::PathBuf;

const T0: Ms = 1_791_000_000_000; // 2026-10-03, a Saturday

fn temp_db() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(kudu_brand::DB_FILE);
    (dir, path)
}

fn feed(rec: &mut Recorder, signals: impl IntoIterator<Item = Signal>) {
    for s in signals {
        rec.signal(&s).unwrap();
    }
}

/// `secs` seconds in one app and window, a heartbeat a second, flushed every second.
fn work(rec: &mut Recorder, start: Ms, secs: i64, app: &str, title: &str) {
    for s in 0..secs {
        let ts = start + s * 1000;
        feed(
            rec,
            [app_hb(ts, app), window_hb(ts, app, title, None, false)],
        );
        rec.flush().unwrap();
    }
}

#[test]
fn the_file_is_encrypted_at_rest() {
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let title = format!("PLANTED-ENC-{}", std::process::id());
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    work(&mut rec, T0, 120, "com.apple.TextEdit", &title);
    let store = rec.into_store().unwrap();
    assert!(
        store.cipher_version().unwrap().starts_with('4'),
        "SQLCipher 4 is linked"
    );

    // Positive control: our independent decryptor finds the title, so the scans below can see.
    let plain = [decrypted_db(&path, &key), decrypted_wal(&path, &key)].concat();
    assert!(
        contains(&plain, &title),
        "the decryptor must see what was written"
    );

    // The bytes on disk show nothing: no title, no SQLite header, no structure.
    let raw = raw_bytes(&path);
    assert!(!contains(&raw, &title));
    assert!(!contains(&raw, "com.apple.TextEdit"));
    assert!(!contains(&raw, "SQLite format 3"));
    let file = std::fs::read(&path).unwrap();
    let zeros = file.iter().filter(|&&b| b == 0).count() as f64 / file.len() as f64;
    assert!(
        zeros < 0.01,
        "an encrypted file looks random; {:.1}% zero bytes",
        zeros * 100.0
    );
    drop(store);

    // Plain SQLite (this library without a key) can't read it.
    let plain_conn = rusqlite::Connection::open(&path).unwrap();
    let err = plain_conn
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_err();
    assert_eq!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::NotADatabase),
        "{err}"
    );
    drop(plain_conn);
    // Nor can the system's own sqlite3, where there is one.
    if let Ok(out) = std::process::Command::new("sqlite3")
        .arg(&path)
        .arg("SELECT count(*) FROM sqlite_master;")
        .output()
    {
        assert!(!out.status.success(), "system sqlite3 opened the file");
        let msg = String::from_utf8_lossy(&out.stderr);
        assert!(
            msg.contains("not a database") || msg.contains("encrypted"),
            "{msg}"
        );
    }

    // A wrong key fails; the right key reads everything back.
    match Store::open_with_key(&path, &Key::generate().unwrap()) {
        Err(Error::WrongKey(_)) => {}
        Err(e) => panic!("expected WrongKey, got {e}"),
        Ok(_) => panic!("a wrong key opened the database"),
    }
    let store = Store::open_with_key(&path, &key).unwrap();
    store.integrity_check().unwrap();
    let events = store.events(HOST, T0, T0 + 200_000).unwrap();
    assert!(events
        .iter()
        .any(|e| matches!(&e.event.data, EventData::Window { title: t, .. } if *t == title)));
}

#[test]
fn delete_last_hour_is_gone_from_queries_and_from_the_file() {
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    // Two hours before the deleted hour, then the last hour in six windows with unique titles.
    work(
        &mut rec,
        T0,
        2 * 3600,
        "com.microsoft.Word",
        "Earlier report KEEP-ME",
    );
    let hour_start = T0 + 2 * HOUR_MS;
    let secrets: Vec<String> = (0..6)
        .map(|i| format!("PLANTED-DEL-{i}-{}", std::process::id()))
        .collect();
    for (i, s) in secrets.iter().enumerate() {
        work(
            &mut rec,
            hour_start + i as Ms * 10 * MINUTE_MS,
            600,
            "com.apple.TextEdit",
            s,
        );
    }
    let now = hour_start + HOUR_MS;
    rec.flush().unwrap();
    rec.store().checkpoint().unwrap();

    // Positive control: before deleting, the decrypted file holds every secret.
    let before = decrypted_db(&path, &key);
    for s in &secrets {
        assert!(
            contains(&before, s),
            "{s} should be in the file before the delete"
        );
    }

    let report = rec.delete_last(HOUR_MS, now).unwrap();
    // Six windows and one app event (the app never changed) lay entirely inside the hour.
    assert_eq!(report.deleted, 7, "{report:?}");

    // Gone from every query.
    let store = rec.store();
    let left = store.events(HOST, now - HOUR_MS, now).unwrap();
    assert!(
        left.iter().all(|e| e.event.end <= now - HOUR_MS),
        "{left:?}"
    );
    let m = metrics::compute(
        store,
        HOST,
        now - HOUR_MS,
        now,
        &MetricsConfig::default(),
        &FixedOffset::UTC,
    )
    .unwrap();
    assert_eq!(m.active_ms, 0);
    let mut export = Vec::new();
    store.export_json(&mut export).unwrap();
    // Gone from the file: decrypted pages (free space included), the WAL, the raw bytes.
    let after = [decrypted_db(&path, &key), decrypted_wal(&path, &key)].concat();
    let raw = raw_bytes(&path);
    for s in &secrets {
        assert!(!contains(&export, s), "{s} in export");
        assert!(
            !contains(&after, s),
            "{s} still in the decrypted file after delete + checkpoint"
        );
        assert!(!contains(&raw, s), "{s} in raw bytes");
    }
    // What was outside the hour is untouched.
    assert!(contains(&after, "Earlier report KEEP-ME"));
    let earlier = metrics::compute(
        store,
        HOST,
        T0,
        now - HOUR_MS,
        &MetricsConfig::default(),
        &FixedOffset::UTC,
    )
    .unwrap();
    assert_eq!(earlier.active_ms, 2 * HOUR_MS);

    // The recorder keeps working after a delete, with new events.
    work(&mut rec, now + 1000, 10, "com.apple.TextEdit", "after");
    let store = rec.into_store().unwrap();
    assert!(!store.events(HOST, now, now + 20_000).unwrap().is_empty());
}

#[test]
fn delete_trims_and_splits_events_that_straddle_the_range() {
    let (_dir, path) = temp_db();
    let mut rec =
        Recorder::new(Store::open_with_key(&path, &Key::generate().unwrap()).unwrap()).unwrap();
    // One 50-minute window: delete 20 minutes from its middle.
    work(&mut rec, T0, 3000, "com.apple.TextEdit", "Long doc");
    rec.delete_range(T0 + 10 * MINUTE_MS, T0 + 30 * MINUTE_MS, T0 + HOUR_MS)
        .unwrap();
    let store = rec.into_store().unwrap();
    let windows: Vec<(Ms, Ms)> = store
        .events(HOST, T0, T0 + HOUR_MS)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.event.data, EventData::Window { .. }))
        .map(|e| (e.event.start - T0, e.event.end - T0))
        .collect();
    assert_eq!(
        windows,
        vec![(0, 10 * MINUTE_MS), (30 * MINUTE_MS, 2_999_000)]
    );
}

#[test]
fn wipe_removes_database_and_key_and_a_fresh_start_makes_new_ones() {
    let (_dir, path) = temp_db();
    let keys = MemoryKeyProvider::new();
    let mut rec = Recorder::new(Store::open(&path, &keys).unwrap()).unwrap();
    let first_key = keys.load().unwrap().expect("first run creates a key");
    work(&mut rec, T0, 30, "com.apple.TextEdit", "PLANTED-WIPE");
    let store = rec.into_store().unwrap();
    assert!(database_files(&path).iter().any(|f| f.exists()));

    store.wipe(&keys).unwrap();
    assert!(keys.load().unwrap().is_none(), "key gone");
    for f in database_files(&path) {
        assert!(!f.exists(), "{} still exists", f.display());
    }

    let store = Store::open(&path, &keys).unwrap();
    let second_key = keys.load().unwrap().expect("fresh start creates a key");
    assert_ne!(first_key, second_key);
    assert!(store.events(HOST, 0, Ms::MAX / 2).unwrap().is_empty());
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len() as i64);
}

#[test]
fn a_database_without_its_key_is_refused_and_can_still_be_wiped() {
    let (_dir, path) = temp_db();
    let dir = path.parent().unwrap().to_path_buf();
    let keys = DevFileKeyProvider::new(dir.join("dev.key"));
    drop(Store::open(&path, &keys).unwrap());
    keys.delete().unwrap(); // an interrupted wipe, or a key store reset
    match Store::open(&path, &keys) {
        Err(Error::KeyMissing(_)) => {}
        other => panic!("expected KeyMissing, got {:?}", other.err()),
    }
    assert!(
        keys.load().unwrap().is_none(),
        "no new key was made for an old file"
    );
    wipe(&path, &keys).unwrap();
    assert!(!path.exists());
}

#[test]
fn migrations_are_versioned_transactional_and_refuse_newer_schemas() {
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let n = MIGRATIONS.len() as i64;
    let store = Store::open_with_key(&path, &key).unwrap();
    assert_eq!(store.schema_version().unwrap(), n);
    drop(store);
    // Reopening applies nothing twice.
    let store = Store::open_with_key(&path, &key).unwrap();
    let rows: i64 = store
        .connection()
        .query_row("SELECT count(*) FROM schema_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, n);
    drop(store);

    // A failing migration leaves nothing behind.
    let mut broken = MIGRATIONS.to_vec();
    broken.push("CREATE TABLE half_done (a); THIS IS NOT SQL;");
    assert!(Store::open_with_migrations(&path, &key, &broken).is_err());
    let store = Store::open_with_key(&path, &key).unwrap();
    assert_eq!(store.schema_version().unwrap(), n);
    let half: i64 = store
        .connection()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'half_done'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(half, 0, "the failed migration rolled back");
    drop(store);

    // A new migration applies once and keeps data.
    let mut next = MIGRATIONS.to_vec();
    next.push("ALTER TABLE events ADD COLUMN extra TEXT;");
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    work(&mut rec, T0, 5, "a", "kept");
    drop(rec.into_store().unwrap());
    let store = Store::open_with_migrations(&path, &key, &next).unwrap();
    assert_eq!(store.schema_version().unwrap(), n + 1);
    assert!(!store.events(HOST, T0, T0 + 10_000).unwrap().is_empty());
    drop(store);

    // An older build refuses a newer schema instead of corrupting it.
    match Store::open_with_key(&path, &key) {
        Err(Error::SchemaTooNew { found, supported }) if found == n + 1 && supported == n => {}
        other => panic!("expected SchemaTooNew, got {:?}", other.err()),
    }
}

/// I5's migration: a store made by I1–I4 (schema 1) keeps its events, contexts and rules.
#[test]
fn a_schema_1_store_migrates_to_contexts_with_its_rules() {
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let mut rec =
        Recorder::new(Store::open_with_migrations(&path, &key, &MIGRATIONS[..1]).unwrap()).unwrap();
    work(&mut rec, T0, 5, "a", "kept");
    let store = rec.into_store().unwrap();
    store
        .connection()
        .execute_batch(
            "INSERT INTO contexts (name, created_ms) VALUES ('job', 1);
             INSERT INTO context_rules (context_id, kind, pattern) VALUES (1, 'app', 'slack');
             INSERT INTO context_rules (context_id, kind, pattern) VALUES (1, 'domain', 'acme.com');",
        )
        .unwrap();
    drop(store);
    let store = Store::open_with_key(&path, &key).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len() as i64);
    let rules = store.rules().unwrap();
    let got: Vec<_> = rules
        .iter()
        .map(|r| (r.kind.as_str(), r.pattern.as_str(), r.context))
        .collect();
    assert_eq!(
        got,
        vec![("app", "slack", Some(1)), ("domain", "acme.com", Some(1))]
    );
    assert_eq!(store.contexts().unwrap()[0].name, "job");
    assert!(!store.events(HOST, T0, T0 + 10_000).unwrap().is_empty());
}

#[test]
fn the_writer_stores_exactly_what_the_heartbeat_rules_say() {
    let (_dir, path) = temp_db();
    let mut rec =
        Recorder::new(Store::open_with_key(&path, &Key::generate().unwrap()).unwrap()).unwrap();
    // A: 60 s, B: 30 s, a 20 s gap, B again 10 s, then locked for a minute while the watcher
    // keeps reporting, then A. Flushed every second, as the daemon will.
    work(&mut rec, T0, 60, "a", "A");
    work(&mut rec, T0 + 60_000, 30, "b", "B");
    work(&mut rec, T0 + 110_000, 10, "b", "B");
    feed(&mut rec, [system(T0 + 120_000, SystemTransition::Lock)]);
    work(&mut rec, T0 + 121_000, 59, "b", "B");
    feed(&mut rec, [system(T0 + 180_000, SystemTransition::Unlock)]);
    work(&mut rec, T0 + 180_000, 5, "a", "A");
    let store = rec.into_store().unwrap();
    let apps: Vec<(Ms, Ms, String)> = store
        .events(HOST, T0, T0 + HOUR_MS)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.event.data {
            EventData::App { app_id, .. } => Some((e.event.start - T0, e.event.end - T0, app_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        apps,
        vec![
            (0, 60_000, "a".into()),
            (60_000, 89_000, "b".into()),
            (110_000, 120_000, "b".into()),
            (180_000, 184_000, "a".into()),
        ]
    );
    let locked: Vec<_> = store
        .events(HOST, T0, T0 + HOUR_MS)
        .unwrap()
        .into_iter()
        .filter(|e| e.event.data == EventData::Locked)
        .map(|e| (e.event.start - T0, e.event.end - T0))
        .collect();
    assert_eq!(locked, vec![(120_000, 180_000)]);
    // While locked, nothing else was stored at all: not even an excluded placeholder.
    let inside: Vec<_> = store
        .events(HOST, T0, T0 + HOUR_MS)
        .unwrap()
        .into_iter()
        .filter(|e| e.event.data != EventData::Locked)
        .filter(|e| e.event.end > T0 + 120_000 && e.event.start < T0 + 180_000)
        .collect();
    assert!(inside.is_empty(), "stored while locked: {inside:?}");
}

/// The 14 Oct lid close, in the order and with the timing the watcher sent it (sleep, then
/// the lock 1.5 s later, the daemon's once-a-second ticks until the machine really slept,
/// the wake, the unlock 14.3 s later): asleep, then locked, then active again, with no
/// untracked or idle second between, and nothing stored while asleep or locked.
#[test]
fn a_real_lid_close_is_asleep_then_locked_then_active() {
    const GAP: Ms = 8_045_737;
    let (_dir, path) = temp_db();
    let mut rec =
        Recorder::new(Store::open_with_key(&path, &Key::generate().unwrap()).unwrap()).unwrap();
    work(&mut rec, T0, 10, "claude", "Claude");
    let (sleep, lock) = (T0 + 10_880, T0 + 12_408);
    feed(&mut rec, [system(sleep, SystemTransition::Sleep)]);
    feed(&mut rec, [system(lock, SystemTransition::Lock)]);
    for s in 11..=42 {
        // The watcher stops sending, but the recorder still ticks and flushes.
        rec.tick(T0 + s * 1000).unwrap();
        rec.flush().unwrap();
    }
    let resumed = T0 + 42_000 + GAP;
    for s in 0..=3 {
        rec.tick(resumed + s * 1000).unwrap();
        rec.flush().unwrap();
    }
    let woke = resumed + 3_716;
    let unlocked = woke + 14_345;
    feed(&mut rec, [system(woke, SystemTransition::Wake)]);
    feed(&mut rec, [system(unlocked, SystemTransition::Unlock)]);
    work(&mut rec, unlocked, 10, "claude", "Claude");
    let store = rec.into_store().unwrap();

    let to = unlocked + 9_000;
    let segs = metrics::timeline(&store, HOST, T0, to).unwrap();
    let states: Vec<(Ms, Ms, State)> = segs.iter().map(|s| (s.start, s.end, s.state)).collect();
    assert_eq!(
        states,
        vec![
            (T0, sleep, State::Active),
            (sleep, woke, State::Asleep),
            (woke, unlocked, State::Locked),
            (unlocked, to, State::Active),
        ]
    );
    let m = metrics::compute(
        &store,
        HOST,
        T0,
        to,
        &MetricsConfig::default(),
        &FixedOffset::UTC,
    )
    .unwrap();
    assert_eq!(m.asleep_ms, woke - sleep, "2 h 14 m asleep");
    assert_eq!(m.locked_ms, unlocked - woke, "14.3 s at the lock screen");
    assert_eq!(m.active_ms, (sleep - T0) + 9_000);
    // The sleep is stored in hour-long pieces, and the lock under it from its own instant.
    let system: Vec<(Ms, Ms, EventData)> = store
        .events(HOST, T0, to)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.event.data, EventData::Asleep | EventData::Locked))
        .map(|e| (e.event.start, e.event.end, e.event.data))
        .collect();
    let total =
        |d: EventData| -> Ms { system.iter().filter(|e| e.2 == d).map(|e| e.1 - e.0).sum() };
    assert_eq!(total(EventData::Asleep), woke - sleep);
    assert_eq!(total(EventData::Locked), unlocked - lock);
    assert!(system.iter().all(|e| e.1 - e.0 <= HOUR_MS));
}

/// The WAL stays small: the checkpoint runs every ~100 pages, and a WAL a large transaction
/// grew is cut back to the limit at the next write after its checkpoint. On the first real day
/// the WAL was 3.9 MB beside a 92 KB database.
#[test]
fn the_wal_stays_small_after_checkpoints() {
    use kudu_core::store::{JOURNAL_SIZE_LIMIT_BYTES, WAL_AUTOCHECKPOINT_PAGES};
    let (_dir, path) = temp_db();
    let wal = database_files(&path)[1].clone();
    let size = |p: &PathBuf| std::fs::metadata(p).map(|m| m.len() as i64).unwrap_or(0);
    let store = Store::open_with_key(&path, &Key::generate().unwrap()).unwrap();
    let mut rec = Recorder::new(store).unwrap();

    // A day's pattern: a switch every few seconds, flushed every second. Far more pages than
    // the default checkpoint's 1000.
    let mut max_wal = 0;
    for s in 0..1_500i64 {
        let ts = T0 + s * 1000;
        let app = format!("app{}", (s / 3) % 7);
        feed(
            &mut rec,
            [app_hb(ts, &app), window_hb(ts, &app, &app, None, false)],
        );
        rec.flush().unwrap();
        max_wal = max_wal.max(size(&wal));
    }
    let pages = rec.store().pages_written();
    assert!(
        pages > 1_200,
        "the test must write past the default checkpoint: {pages}"
    );
    assert!(
        max_wal <= JOURNAL_SIZE_LIMIT_BYTES,
        "the WAL reached {max_wal} bytes"
    );

    // One large transaction (thousands of events in one flush) grows the WAL past the limit;
    // the next writes after its checkpoint cut it back.
    let long = "x".repeat(300);
    for s in 0..4_000i64 {
        let ts = T0 + 2_000_000 + s * 1000;
        let title = format!("bulk {s} {long}");
        // Two apps in turn, so every heartbeat is a new event (a title alone would fold).
        let app = if s % 2 == 0 { "bulk-a" } else { "bulk-b" };
        feed(&mut rec, [window_hb(ts, app, &title, None, false)]);
    }
    rec.flush().unwrap();
    let grown = size(&wal);
    assert!(grown > JOURNAL_SIZE_LIMIT_BYTES, "precondition: {grown}");
    work(&mut rec, T0 + 7_000_000, 5, "a", "A");
    let after = size(&wal);
    assert!(
        after <= JOURNAL_SIZE_LIMIT_BYTES,
        "the WAL stayed at {after} bytes (was {grown})"
    );
    let store = rec.into_store().unwrap();
    store.integrity_check().unwrap();
    // The behaviour above is the test; the settings are checked last, so a missing one is
    // caught by what it does.
    assert_eq!(
        store.pragma("wal_autocheckpoint").unwrap(),
        WAL_AUTOCHECKPOINT_PAGES.to_string()
    );
    assert_eq!(
        store.pragma("journal_size_limit").unwrap(),
        JOURNAL_SIZE_LIMIT_BYTES.to_string()
    );
}

#[test]
fn pause_records_nothing_and_survives_a_restart() {
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    work(&mut rec, T0, 10, "a", "before");
    rec.pause(T0 + 10_000, None).unwrap();
    work(&mut rec, T0 + 11_000, 10, "a", "PLANTED-PAUSED");
    // Restart while paused.
    let store = rec.into_store().unwrap();
    let mut rec = Recorder::new(store).unwrap();
    assert!(rec.paused().is_some());
    work(&mut rec, T0 + 30_000, 10, "a", "PLANTED-PAUSED");
    rec.resume(T0 + 40_000).unwrap();
    work(&mut rec, T0 + 40_000, 10, "a", "after");
    // A timed pause ends by itself.
    rec.pause(T0 + 50_000, Some(T0 + 60_000)).unwrap();
    work(&mut rec, T0 + 51_000, 20, "a", "after");
    assert!(rec.paused().is_none());
    let store = rec.into_store().unwrap();
    store.checkpoint().unwrap();
    let titles: Vec<String> = store
        .events(HOST, T0, T0 + HOUR_MS)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.event.data {
            EventData::Window { title, .. } => Some(title),
            _ => None,
        })
        .collect();
    assert!(!titles.iter().any(|t| t.contains("PLANTED")), "{titles:?}");
    assert!(!contains(&decrypted_db(&path, &key), "PLANTED-PAUSED"));
    let m = metrics::compute(
        &store,
        HOST,
        T0,
        T0 + HOUR_MS,
        &MetricsConfig::default(),
        &FixedOffset::UTC,
    )
    .unwrap();
    // 0-10 s (closed at the pause), 40-50 s (closed at the second pause), 60-70 s (after the
    // timed pause ended by itself).
    assert_eq!(m.active_ms, 30_000);
}

#[test]
fn retention_prunes_everything_older_than_n_days() {
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let mut rec = Recorder::new(Store::open_with_key(&path, &key).unwrap()).unwrap();
    let day = 24 * HOUR_MS;
    for d in 0..20 {
        work(&mut rec, T0 + d * day, 30, "a", &format!("day {d}"));
    }
    rec.set_retention_days(Some(14)).unwrap();
    let now = T0 + 20 * day;
    rec.apply_retention(now).unwrap();
    let store = rec.into_store().unwrap();
    let all = store.events(HOST, 0, Ms::MAX / 4).unwrap();
    assert!(!all.is_empty());
    assert!(
        all.iter().all(|e| e.event.start >= now - 14 * day),
        "nothing older than 14 days"
    );
    assert!(!contains(&decrypted_db(&path, &key), "day 5"));
}

#[test]
fn export_holds_every_event_and_setting() {
    let (_dir, path) = temp_db();
    let mut rec =
        Recorder::new(Store::open_with_key(&path, &Key::generate().unwrap()).unwrap()).unwrap();
    rec.set_user_exclusions(
        &["com.example.diary".into()],
        &["therapy.example".into()],
        T0,
    )
    .unwrap();
    work(&mut rec, T0, 20, "a", "one");
    work(&mut rec, T0 + 20_000, 20, "b", "two");
    let store = rec.into_store().unwrap();
    let mut out = Vec::new();
    let n = store.export_json(&mut out).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let total: i64 = store
        .connection()
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n as i64, total);
    assert_eq!(v["events"].as_array().unwrap().len() as i64, total);
    assert_eq!(v["format"], kudu_brand::EXPORT_FORMAT);
    assert_eq!(v["settings"]["excluded_domains"][0], "therapy.example");
    assert!(v["buckets"].as_array().unwrap().len() >= 2);
}

/// I5: a label says what a span was; deleting the span's events takes its labels too, and the
/// contexts' tables are in the export.
#[test]
fn deleting_a_range_takes_its_labels() {
    use kudu_core::contexts::Activity;
    use kudu_core::store::Label;
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let mut store = Store::open_with_key(&path, &key).unwrap();
    let id = store.create_context("acme", None, None).unwrap();
    let label = |start: i64, end: i64| Label {
        start,
        end,
        context: Some(id),
        activity: Activity::Writing,
    };
    store
        .put_labels(
            HOST,
            &[label(T0, T0 + 60_000), label(T0 + 600_000, T0 + 660_000)],
        )
        .unwrap();
    // Labelling a span again replaces what it overlaps.
    store
        .put_labels(HOST, &[label(T0 + 30_000, T0 + 90_000)])
        .unwrap();
    assert_eq!(store.labels(HOST, T0, T0 + 3_600_000).unwrap().len(), 2);
    store.delete_range(T0, T0 + 120_000).unwrap();
    let left = store.labels(HOST, T0, T0 + 3_600_000).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].start, T0 + 600_000);
}

/// I5: the model's cache keeps a salted hash of what an answer is about, never its text: not
/// in a query, not in the decrypted pages.
#[test]
fn cached_answers_keep_no_title() {
    use kudu_core::contexts::{Activity, Answer, Item};
    let (_dir, path) = temp_db();
    let key = Key::generate().unwrap();
    let mut store = Store::open_with_key(&path, &key).unwrap();
    let item = Item {
        app: "com.apple.preview".into(),
        doc: Some("/u/a/PLANTED-CACHE-TITLE.pdf".into()),
        domain: None,
        title: Some("PLANTED-CACHE-TITLE".into()),
    };
    let answer = Answer {
        context: None,
        p_context: 0.0,
        activity: Some(Activity::Learning),
        p_activity: 0.8,
    };
    store
        .put_answers(&[(item.key(), answer.clone())], "test")
        .unwrap();
    assert_eq!(
        store.answers_for([&item]).unwrap().get(&item.key()),
        Some(&answer)
    );
    store.checkpoint().unwrap();
    let pages = decrypted_db(&path, &key);
    assert!(
        !contains(&pages, "PLANTED-CACHE-TITLE"),
        "the cache holds the title"
    );
}
