//! End-to-end tests of the `solo` binary: each spawns the real binary against a temp
//! database and a dev key file, never the OS key store.

use std::path::Path;
use std::process::{Command, Output};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_solo"))
        .args(args)
        .env("SOLO_DB", dir.join("solo.db"))
        .env("SOLO_DEV_KEY_FILE", dir.join("dev.key"))
        .output()
        .expect("run the solo binary")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn ingest_then_key_matches_for_employee() {
    // The employee persona is the smallest week, so this test stays fast.
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["ingest", "--persona", "employee"]);
    assert!(out.status.success(), "{}", stderr(&out));

    let out = run(dir.path(), &["key", "--persona", "employee"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(!text.contains("MISMATCH"), "{text}");
    assert!(text.contains("ok active_ms"), "{text}");
}

#[test]
fn export_json_has_the_right_format_and_no_planted_secrets() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["ingest", "--persona", "employee"])
        .status
        .success());

    let out_path = dir.path().join("f.json");
    let out = run(dir.path(), &["export", "--out", out_path.to_str().unwrap()]);
    assert!(out.status.success(), "{}", stderr(&out));

    let contents = std::fs::read_to_string(&out_path).unwrap();
    assert!(
        contents.contains("\"format\":\"solo-export\""),
        "{contents}"
    );
    // Every planted secret in every persona fixture is prefixed "PLANTED"; none of them
    // should ever reach the export.
    assert!(!contents.contains("PLANTED"), "{contents}");
}

#[test]
fn wipe_requires_yes_and_removes_the_database_and_key() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["ingest", "--persona", "employee"])
        .status
        .success());

    let db = dir.path().join("solo.db");
    let key_file = dir.path().join("dev.key");
    assert!(db.exists());
    assert!(key_file.exists());
    let key_before = std::fs::read_to_string(&key_file).unwrap();

    let out = run(dir.path(), &["wipe"]);
    assert!(!out.status.success());
    assert!(
        db.exists(),
        "wipe without --yes must not touch the database"
    );

    let out = run(dir.path(), &["wipe", "--yes"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!db.exists());
    assert!(!key_file.exists());

    let out = run(dir.path(), &["status"]);
    assert!(out.status.success(), "{}", stderr(&out));
    // Either the database stays missing, or `status` opened (and so created) a fresh one;
    // if it did, it must hold a different key than before the wipe.
    if key_file.exists() {
        let key_after = std::fs::read_to_string(&key_file).unwrap();
        assert_ne!(key_before, key_after);
    } else {
        assert!(!db.exists());
    }
}

#[test]
fn delete_a_persona_day_then_metrics_shows_zero_active_time() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["ingest", "--persona", "employee"])
        .status
        .success());

    let w = solo_fixtures::week(
        solo_fixtures::PersonaId::Employee,
        solo_fixtures::DEFAULT_SEED,
    );
    let tz = solo_core::time::FixedOffset::minutes(w.settings.tz_offset_min);
    let day = solo_core::time::local(&tz, w.from_ms).date;
    let next = day.succ();

    let out = run(
        dir.path(),
        &[
            "delete",
            "--from",
            &day.to_string(),
            "--to",
            &next.to_string(),
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));

    let out = run(
        dir.path(),
        &["metrics", "--day", &day.to_string(), "--json"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("valid json");
    assert_eq!(v["active_ms"], 0, "{v}");
}
