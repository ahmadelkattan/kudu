//! End-to-end tests of the `kudu` binary: each spawns the real binary against a temp
//! database and a dev key file, never the OS key store.

use std::path::Path;
use std::process::{Command, Output};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kudu"))
        .args(args)
        .env(kudu_brand::ENV_DB, dir.join(kudu_brand::DB_FILE))
        .env(kudu_brand::ENV_DEV_KEY_FILE, dir.join("dev.key"))
        .output()
        .expect("run the binary")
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
        contents.contains(&format!("\"format\":\"{}\"", kudu_brand::EXPORT_FORMAT)),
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

    let db = dir.path().join(kudu_brand::DB_FILE);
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

    let w = kudu_fixtures::week(
        kudu_fixtures::PersonaId::Employee,
        kudu_fixtures::DEFAULT_SEED,
    );
    let tz = kudu_core::time::FixedOffset::minutes(w.settings.tz_offset_min);
    let day = kudu_core::time::local(&tz, w.from_ms).date;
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

#[test]
fn brand_prints_every_name_for_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["brand", "--shell"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    let n = kudu_brand::ACTIVE;
    for (var, value) in [
        ("BIN", kudu_brand::BIN),
        ("DISPLAY_NAME", n.display_name),
        ("APP_BUNDLE", n.app_bundle),
        ("BUNDLE_ID", n.bundle_id),
        ("LAUNCHD_LABEL", n.launchd_label()),
        ("SIGNING_IDENTITY", n.signing_identity),
        ("ENV_PREFIX", kudu_brand::ENV_PREFIX),
        ("SOCKET_FILE", kudu_brand::SOCKET_FILE),
    ] {
        let line = format!("BRAND_{var}='{value}'");
        assert!(text.lines().any(|l| l == line), "{line} in:\n{text}");
    }
    // A shell reads the values back exactly, spaces included.
    #[cfg(unix)]
    {
        let script = "eval \"$(\"$0\" brand --shell)\"; printf '%s|%s' \"$BRAND_APP_BUNDLE\" \"$BRAND_SOCKET\"";
        let out = Command::new("/bin/sh")
            .args(["-c", script, env!("CARGO_BIN_EXE_kudu")])
            .output()
            .unwrap();
        let socket = kudu_daemon::paths::default_db()
            .unwrap()
            .with_file_name(kudu_brand::SOCKET_FILE);
        assert_eq!(
            stdout(&out),
            format!("{}|{}", n.app_bundle, socket.display()),
            "{}",
            stderr(&out)
        );
    }
    let out = run(dir.path(), &["brand", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["BUNDLE_ID"], n.bundle_id);
    assert_eq!(json["BIN"], kudu_brand::BIN);
}

/// `kudu status` names what is left of the dev install made before the rename, and says
/// nothing of it when nothing is left. It never reads the Keychain.
#[cfg(target_os = "macos")]
#[test]
fn status_names_the_old_install() {
    use kudu_daemon::migrate::Layout;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let status = || {
        let out = Command::new(env!("CARGO_BIN_EXE_kudu"))
            .arg("status")
            .env("HOME", &home)
            .env(kudu_brand::ENV_DB, dir.path().join(kudu_brand::DB_FILE))
            .env(kudu_brand::ENV_DEV_KEY_FILE, dir.path().join("dev.key"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        stdout(&out)
    };
    let text = status();
    assert!(!text.contains(kudu_brand::LEGACY_DISPLAY_NAME), "{text}");

    let l = Layout::macos(&home, &kudu_brand::ACTIVE);
    std::fs::create_dir_all(l.old_plist.parent().unwrap()).unwrap();
    std::fs::write(&l.old_plist, "<plist/>").unwrap();
    std::fs::create_dir_all(&l.old_app).unwrap();
    let text = status();
    for part in [
        kudu_brand::LEGACY_DISPLAY_NAME.to_string(),
        kudu_brand::LEGACY_LABEL.to_string(),
        l.old_app.display().to_string(),
    ] {
        assert!(text.contains(&part), "{part} in:\n{text}");
    }
}

#[test]
fn status_reports_the_stores_disk_use() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["ingest", "--persona", "employee"])
        .status
        .success());
    let db = std::fs::metadata(dir.path().join(kudu_brand::DB_FILE))
        .unwrap()
        .len();
    let out = run(dir.path(), &["status"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    let line = text
        .lines()
        .find(|l| l.starts_with("disk: "))
        .unwrap_or_else(|| panic!("no disk line: {text}"));
    assert!(
        line.contains("(database ") && line.contains(", WAL "),
        "{line}"
    );

    let out = run(dir.path(), &["status", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let d = &v["disk"];
    assert_eq!(d["database_bytes"].as_u64(), Some(db), "{v}");
    let parts: u64 = ["database_bytes", "wal_bytes", "shm_bytes"]
        .iter()
        .map(|k| d[*k].as_u64().unwrap())
        .sum();
    assert_eq!(d["total_bytes"].as_u64(), Some(parts));
}

#[test]
fn tools_lists_a_days_time_per_known_tool() {
    // The multi-hat persona's Monday: Slack, VS Code, Chrome on GitHub and Docs, Zoom …
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["ingest", "--persona", "multi-hat"])
        .status
        .success());
    let w = kudu_fixtures::week(
        kudu_fixtures::PersonaId::MultiHat,
        kudu_fixtures::DEFAULT_SEED,
    );
    let tz = kudu_core::time::FixedOffset::minutes(w.settings.tz_offset_min);
    let day = kudu_core::time::local(&tz, w.from_ms).date.to_string();
    let out = run(dir.path(), &["tools", "--day", &day, "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let r: kudu_core::tools::ToolReport = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(r.registry_version, 1);
    assert!(!r.tools.is_empty(), "{r:?}");
    // The day's tools and the rest add up to the day's active time outside excluded apps.
    let m = run(dir.path(), &["metrics", "--day", &day, "--json"]);
    let m: serde_json::Value = serde_json::from_str(&stdout(&m)).unwrap();
    let counted: i64 = r.tools.iter().map(|t| t.ms).sum::<i64>() + r.unregistered_ms;
    assert_eq!(
        counted,
        m["active_ms"].as_i64().unwrap() - m["excluded_ms"].as_i64().unwrap()
    );
    let text = stdout(&run(dir.path(), &["tools", "--day", &day]));
    assert!(text.contains("registry version 1"), "{text}");
}
