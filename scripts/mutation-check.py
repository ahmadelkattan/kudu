#!/usr/bin/env python3
"""Proves the tests can fail: breaks the design on purpose, one way at a time, and requires
the named tests to fail. Restores every file afterwards.

    python3 scripts/mutation-check.py            # all mutations
    python3 scripts/mutation-check.py crash      # those whose name contains "crash"
    python3 scripts/mutation-check.py --check    # only check every mutation still applies

A mutation whose text is not found is reported as STALE (the code moved; update it here).
"""

import pathlib
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent

# (name, file, [(old, new), ...], cargo test arguments that must fail)
MUTATIONS = [
    (
        "heartbeat: bridge gaps (no pulse check)",
        "crates/core/src/heartbeat.rs",
        [("if ts - end > pulse_ms {", "if false {")],
        ["-p", "solo-core", "--lib", "heartbeat::"],
    ),
    (
        "heartbeat: merge changed data",
        "crates/core/src/heartbeat.rs",
        [("} else if l.event.data == data {", "} else if true {")],
        ["-p", "solo-core", "--lib", "heartbeat::"],
    ),
    (
        "heartbeat: record while locked or asleep (both guards off)",
        "crates/core/src/heartbeat.rs",
        [("        !(self.locked || self.asleep)", "        true"), ("        if self.locked || self.asleep {", "        if false {")],
        ["-p", "solo-core", "--test", "store", "the_writer_stores_exactly"],
    ),
    (
        "heartbeat: no backward-jump detection",
        "crates/core/src/heartbeat.rs",
        [("if ts < end - jitter_ms {", "if false {")],
        ["-p", "solo-core", "--lib", "heartbeat::"],
    ),
    (
        "privacy: excluded apps recorded",
        "crates/core/src/privacy/mod.rs",
        [("self.excluded_apps.contains(&app_id)", "false")],
        ["-p", "solo-core", "--test", "privacy"],
    ),
    (
        "privacy: private windows recorded",
        "crates/core/src/privacy/mod.rs",
        [("if w.private ||", "if false ||"), ("if b.private {", "if false {")],
        ["-p", "solo-core", "--test", "privacy"],
    ),
    (
        "privacy: excluded domains recorded",
        "crates/core/src/privacy/mod.rs",
        [("        if self.url_excluded(&url) {", "        if false {")],
        ["-p", "solo-core", "--test", "privacy"],
    ),
    (
        "privacy: no redaction",
        "crates/core/src/privacy/redact.rs",
        [("pub fn redact(s: &str) -> Cow<'_, str> {", "pub fn redact(s: &str) -> Cow<'_, str> {\n    #[allow(unreachable_code)]\n    return Cow::Borrowed(s);")],
        ["-p", "solo-core", "--test", "privacy"],
    ),
    (
        "privacy: query strings kept",
        "crates/core/src/privacy/url.rs",
        [("    let path = strip_query_fragment(after);", "    let path = after;")],
        ["-p", "solo-core", "--test", "privacy"],
    ),
    (
        "store: no encryption key",
        "crates/core/src/store.rs",
        [("\"PRAGMA key = \\\"x'{}'\\\";\",", "\"SELECT '{}';\",")],
        ["-p", "solo-core", "--test", "store", "the_file_is_encrypted_at_rest"],
    ),
    (
        "store: secure_delete off",
        "crates/core/src/store.rs",
        [("PRAGMA secure_delete = ON;", "PRAGMA secure_delete = OFF;")],
        ["-p", "solo-core", "--test", "store", "delete_last_hour"],
    ),
    (
        "store: no checkpoint after delete",
        "crates/core/src/store.rs",
        [("        tx.commit()?;\n        self.checkpoint()?;\n        Ok(report)", "        tx.commit()?;\n        Ok(report)")],
        ["-p", "solo-core", "--test", "store", "delete_last_hour"],
    ),
    (
        "store: batch not atomic (a transaction per row)",
        "crates/core/src/store.rs",
        [
            (
                "        let tx = self.conn.transaction()?;\n        let mut new_buckets = Vec::new();\n        for w in writes.iter_mut() {\n",
                "        let mut new_buckets = Vec::new();\n        for w in writes.iter_mut() {\n            let tx = self.conn.transaction()?;\n",
            ),
            (
                "            }\n        }\n        tx.commit()?;\n        self.buckets.extend(new_buckets);",
                "            }\n            tx.commit()?;\n        }\n        self.buckets.extend(new_buckets);",
            ),
        ],
        ["-p", "solo-core", "--test", "crash", "--", "--test-threads=1"],
    ),
    (
        "store: migrations outside a transaction",
        "crates/core/src/store.rs",
        [("            let tx = self.conn.transaction()?;\n            tx.execute_batch(sql)?;", "            self.conn.execute_batch(sql)?;\n            let tx = self.conn.transaction()?;")],
        ["-p", "solo-core", "--test", "store", "migrations"],
    ),
    (
        "store: wipe keeps the key",
        "crates/core/src/store.rs",
        [("pub fn wipe(path: &Path, keys: &dyn KeyProvider) -> Result<()> {\n    keys.delete()?;", "pub fn wipe(path: &Path, keys: &dyn KeyProvider) -> Result<()> {\n    let _ = keys;")],
        ["-p", "solo-core", "--test", "store", "wipe_removes"],
    ),
    (
        "recorder: pause records",
        "crates/core/src/recorder.rs",
        [("        if self.paused_at(hb.ts)? {", "        if self.paused_at(hb.ts)? && false {")],
        ["-p", "solo-core", "--test", "store", "pause_records_nothing"],
    ),
    (
        "recorder: retention keeps everything",
        "crates/core/src/recorder.rs",
        [("Ok(Some(self.store.prune_before(now - days as Ms * DAY_MS)?))", "Ok(Some(self.store.prune_before(now - (days as Ms + 7) * DAY_MS)?))")],
        ["-p", "solo-core", "--test", "store", "retention"],
    ),
    (
        "segments: browser time counted when the browser is behind",
        "crates/core/src/segments.rs",
        [(".find(|(b, d)| *b == app && d.is_some())", ".find(|(b, d)| (*b == app || true) && d.is_some())")],
        ["-p", "solo-core", "--test", "replay"],
    ),
    (
        "segments: overlaps after a backward jump counted twice",
        "crates/core/src/segments.rs",
        [("        if s >= max_end {", "        if true {")],
        ["-p", "solo-core", "--test", "replay"],
    ),
    (
        "segments: idle counted as active",
        "crates/core/src/segments.rs",
        [("        } else if idle {", "        } else if false {")],
        ["-p", "solo-core", "--test", "replay"],
    ),
    (
        "metrics: switches across idle",
        "crates/core/src/metrics.rs",
        [("if prev.end == s.start && prev.state.is_active_time() && identity(prev) != identity(s) {", "if prev.end <= s.start && identity(prev) != identity(s) && prev.state != State::Asleep {")],
        ["-p", "solo-core", "--test", "replay"],
    ),
    (
        "metrics: focus blocks survive locks",
        "crates/core/src/metrics.rs",
        [("                    || matches!(s.state, State::Locked | State::Asleep)\n", "")],
        ["-p", "solo-core", "--lib", "metrics::"],
    ),
    (
        "metrics: weekends count as working time",
        "crates/core/src/metrics.rs",
        [("let inside = if cfg.working_hours.weekdays[l.weekday as usize] {", "let inside = if true {")],
        ["-p", "solo-core", "--test", "replay"],
    ),
]


def cargo_test(args):
    cmd = ["cargo", "test", "--quiet", *args]
    p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True)
    return p.returncode, p.stdout + p.stderr


def main():
    only = sys.argv[1] if len(sys.argv) > 1 else ""
    if only == "--check":
        stale = [n for n, rel, edits, _ in MUTATIONS if not all(o in (ROOT / rel).read_text() for o, _ in edits)]
        for n in stale:
            print(f"STALE   {n}")
        print(f"{len(MUTATIONS) - len(stale)}/{len(MUTATIONS)} mutations apply")
        sys.exit(1 if stale else 0)
    results = []
    for name, rel, edits, args in MUTATIONS:
        if only and only not in name:
            continue
        path = ROOT / rel
        original = path.read_text()
        mutated = original
        stale = False
        for old, new in edits:
            if old not in mutated:
                stale = True
                break
            mutated = mutated.replace(old, new, 1)
        if stale:
            results.append((name, "STALE", 0.0))
            print(f"STALE   {name}: text not found in {rel}", flush=True)
            continue
        start = time.time()
        try:
            path.write_text(mutated)
            code, out = cargo_test(args)
        finally:
            path.write_text(original)
        took = time.time() - start
        if "error[E" in out or "could not compile" in out:
            verdict = "NOBUILD"
        elif code != 0:
            verdict = "CAUGHT"
        else:
            verdict = "MISSED"
        results.append((name, verdict, took))
        print(f"{verdict:7} {name} ({took:.0f} s)", flush=True)
        if verdict == "NOBUILD":
            print(out[-2000:])
    bad = [r for r in results if r[1] != "CAUGHT"]
    print(f"\n{len(results) - len(bad)}/{len(results)} mutations caught")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
