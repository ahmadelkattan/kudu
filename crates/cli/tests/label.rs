//! The label tool, scripted (I5's test 7): the real binary walks a persona day's stretches with
//! keys from a script, stores the labels, and `eval` reads them back as the answer key. Also:
//! contexts, rules and labels are in the export, and a wipe takes them all.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn cmd(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kudu"));
    c.args(args)
        .env(kudu_brand::ENV_DB, dir.join(kudu_brand::DB_FILE))
        .env(kudu_brand::ENV_DEV_KEY_FILE, dir.join("dev.key"))
        // No model in these tests: the sidecar beside the test binary doesn't exist.
        .env(kudu_brand::ENV_MODEL_BIN, dir.join("no-sidecar"));
    c
}

fn run(dir: &Path, args: &[&str]) -> Output {
    let out = cmd(dir, args).output().expect("run the binary");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn json(dir: &Path, args: &[&str]) -> serde_json::Value {
    serde_json::from_slice(&run(dir, args).stdout).expect("json")
}

/// The multi-hat persona's Monday (its week starts on 5 October 2026).
const DAY: &str = "2026-10-05";

#[test]
fn a_scripted_label_run_stores_labels_and_eval_reads_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    run(d, &["ingest", "--persona", "multi-hat"]);
    // Confirm the day job's suggestion (the one with the most time).
    let suggestions = json(d, &["contexts", "suggest", "--days", "1000", "--json"]);
    let first = &suggestions[0];
    let id = first["id"].as_str().unwrap();
    run(
        d,
        &[
            "contexts", "confirm", id, "--days", "1000", "--name", "Day job", "--mode", "job",
        ],
    );

    let stretches = json(d, &["classify", "--day", DAY, "--no-model", "--json"]);
    let stretches = stretches.as_array().unwrap();
    assert!(stretches.len() > 6);
    // The first six stretches all have an activity type guessed (no PDF among them).
    for s in &stretches[..6] {
        assert!(!s["activity"].is_null(), "{s}");
    }

    // Accept five guesses; on the sixth, say "no context" (0) and accept; then quit.
    let mut child = cmd(d, &["label", "--day", DAY, "--no-model"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\n\n\n\n\n0\nq")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("labelled 6 of"), "{said}");

    let report = json(d, &["eval", "--days", DAY, "--json"]);
    let ms = |s: &serde_json::Value| s["active_ms"].as_i64().unwrap();
    let labelled: i64 = stretches[..6].iter().map(ms).sum();
    assert_eq!(report["labelled_ms"].as_i64(), Some(labelled));
    assert_eq!(report["stretches"].as_u64(), Some(6));
    // The labels are the guesses, but for the sixth one's context.
    assert_eq!(
        report["activity"]["all"]["right_ms"].as_i64(),
        Some(labelled)
    );
    let sixth_had_context = !stretches[5]["context"].is_null();
    let want_right = labelled
        - if sixth_had_context {
            ms(&stretches[5])
        } else {
            0
        };
    assert_eq!(
        report["context"]["all"]["right_ms"].as_i64(),
        Some(want_right)
    );

    // Labelling again replaces, never duplicates: accept the first one again, then quit.
    let mut child = cmd(d, &["label", "--day", DAY, "--no-model"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // The session starts at the first unlabelled stretch; go back to the first and accept it.
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"kkkkkkk\nq")
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    let again = json(d, &["eval", "--days", DAY, "--json"]);
    assert_eq!(again["labelled_ms"], report["labelled_ms"]);

    // The export holds the contexts, their rules and the labels; the wipe takes them.
    let out_path = d.join("export.json");
    run(d, &["export", "--out", out_path.to_str().unwrap()]);
    let export: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out_path).unwrap()).unwrap();
    assert_eq!(export["contexts"][0]["name"], "Day job");
    assert!(!export["rules"].as_array().unwrap().is_empty());
    assert_eq!(export["labels"].as_array().unwrap().len(), 6);
    run(d, &["wipe", "--yes"]);
    run(d, &["ingest", "--persona", "employee"]);
    let state = json(d, &["contexts", "rules", "--json"]);
    assert_eq!(
        state.as_array().map(|a| a.len()),
        Some(0),
        "a new store has no rules"
    );
}

/// A stand-in model sidecar in Python (any Unix has one): the protocol, no model. It answers
/// each step's first choice with p = 0.9.
#[cfg(unix)]
const FAKE_SIDECAR: &str = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    if not line.strip():
        continue
    r = json.loads(line)
    if r["op"] == "prefix":
        print(json.dumps({"ok": True, "tokens": 1}), flush=True)
    else:
        a = [{"choice": s["choices"][0], "p": 0.9} for s in r["steps"]]
        print(json.dumps({"id": r["id"], "answers": a}), flush=True)
"#;

/// I5's battery rule, through the real binary: on a battery under half the model never runs
/// (the rules still do); at 80% it does. Power is faked with the tests' variable.
#[cfg(unix)]
#[test]
fn the_model_never_runs_on_a_battery_under_the_threshold() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let sidecar = d.join("sidecar.py");
    std::fs::write(&sidecar, FAKE_SIDECAR).unwrap();
    std::fs::set_permissions(&sidecar, std::fs::Permissions::from_mode(0o755)).unwrap();
    let model = d.join("model.gguf");
    std::fs::write(&model, b"not used by the stand-in").unwrap();
    run(d, &["ingest", "--persona", "multi-hat"]);
    let suggestions = json(d, &["contexts", "suggest", "--days", "1000", "--json"]);
    run(
        d,
        &[
            "contexts",
            "confirm",
            suggestions[0]["id"].as_str().unwrap(),
            "--days",
            "1000",
        ],
    );
    let classify = |power: &str| {
        let out = cmd(d, &["classify", "--day", DAY, "--json"])
            .env(kudu_brand::ENV_MODEL_BIN, &sidecar)
            .env(kudu_brand::ENV_MODEL, &model)
            .env(kudu_brand::env_var("TEST_POWER"), power)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (
            String::from_utf8_lossy(&out.stderr).into_owned(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let answers = || {
        let out = run(d, &["model"]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (said, _) = classify("battery:49");
    assert!(said.contains("the battery is at 49%"), "{said}");
    assert!(answers().contains(" 0 cached answers"), "{}", answers());
    let (said, stretches) = classify("battery:80");
    assert!(!said.contains("battery"), "{said}");
    assert!(
        stretches.contains("\"cache\""),
        "the model's answers are used"
    );
    assert!(!answers().contains(" 0 cached answers"), "{}", answers());
}
