#!/usr/bin/env python3
"""Proves the tests can fail: breaks the design on purpose, one way at a time, and requires
the named tests to fail. Restores every file afterwards.

    python3 scripts/mutation-check.py            # all mutations
    python3 scripts/mutation-check.py crash      # those whose name contains "crash"
    python3 scripts/mutation-check.py --check    # only check every mutation still applies

A mutation whose text is not found is reported as STALE (the code moved; update it here).
A mutation of code that only one OS compiles or tests (the Unix socket, launchd, the named
pipe) names that OS, and on any other it is reported as SKIP, not counted: run the check on
each OS (I1 to R1 ran it on the Mac; I3 on Windows).

Files are read and restored byte for byte, so a Windows checkout's CRLF line endings survive.
"""

import pathlib
import platform
import re
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
BRAND = (ROOT / "crates/brand/src/lib.rs").read_text(encoding="utf-8")

SYSTEM = platform.system()  # "Darwin", "Linux", "Windows"


def runs_here(where):
    """Whether a mutation for `where` (None: every OS) can be caught on this OS."""
    return where is None or {
        "unix": SYSTEM in ("Darwin", "Linux"),
        "macos": SYSTEM == "Darwin",
        "windows": SYSTEM == "Windows",
    }[where]


def brand(const):
    """A name's value, read from crates/brand: this script never types one."""
    return re.search(rf'pub const {const}: &str = "([^"]*)";', BRAND).group(1)


def dev(field):
    """A field of the dev names (the first `Names` in crates/brand)."""
    return re.search(rf'{field}: "([^"]*)",', BRAND).group(1)


# (name, file, [(old, new), ...], cargo test arguments that must fail[, the only OS: "unix",
# "macos" or "windows"])
MUTATIONS = [
    (
        "heartbeat: bridge gaps (no pulse check)",
        "crates/core/src/heartbeat.rs",
        [("if ts - end > pulse_ms {", "if false {")],
        ["-p", "kudu-core", "--lib", "heartbeat::"],
    ),
    (
        "heartbeat: merge changed data",
        "crates/core/src/heartbeat.rs",
        [("} else if l.event.data == data {", "} else if true {")],
        ["-p", "kudu-core", "--lib", "heartbeat::"],
    ),
    (
        "heartbeat: record while locked or asleep (both guards off)",
        "crates/core/src/heartbeat.rs",
        [("        !(self.locked || self.asleep)", "        true"), ("        if self.locked || self.asleep {", "        if false {")],
        ["-p", "kudu-core", "--test", "store", "the_writer_stores_exactly"],
    ),
    (
        "heartbeat: no backward-jump detection",
        "crates/core/src/heartbeat.rs",
        [("if ts < end - jitter_ms {", "if false {")],
        ["-p", "kudu-core", "--lib", "heartbeat::"],
    ),
    (
        "privacy: excluded apps recorded",
        "crates/core/src/privacy/mod.rs",
        [("self.excluded_apps.contains(&app_id)", "false")],
        ["-p", "kudu-core", "--test", "privacy"],
    ),
    (
        "privacy: private windows recorded",
        "crates/core/src/privacy/mod.rs",
        [("if w.private ||", "if false ||"), ("if b.private ||", "if false ||")],
        ["-p", "kudu-core", "--test", "privacy"],
    ),
    (
        "privacy: excluded domains recorded",
        "crates/core/src/privacy/mod.rs",
        [("if self.url_excluded(&url)", "if false"), ("if self.url_excluded(&url)", "if false")],
        ["-p", "kudu-core", "--test", "privacy"],
    ),
    (
        "privacy: no redaction",
        "crates/core/src/privacy/redact.rs",
        [("pub fn redact(s: &str) -> Cow<'_, str> {", "pub fn redact(s: &str) -> Cow<'_, str> {\n    #[allow(unreachable_code)]\n    return Cow::Borrowed(s);")],
        ["-p", "kudu-core", "--test", "privacy"],
    ),
    (
        "privacy: query strings kept",
        "crates/core/src/privacy/url.rs",
        [("    let path = strip_query_fragment(after);", "    let path = after;")],
        ["-p", "kudu-core", "--test", "privacy"],
    ),
    (
        "store: no encryption key",
        "crates/core/src/store.rs",
        [("\"PRAGMA key = \\\"x'{}'\\\";\",", "\"SELECT '{}';\",")],
        ["-p", "kudu-core", "--test", "store", "the_file_is_encrypted_at_rest"],
    ),
    (
        "store: secure_delete off",
        "crates/core/src/store.rs",
        [("PRAGMA secure_delete = ON;", "PRAGMA secure_delete = OFF;")],
        ["-p", "kudu-core", "--test", "store", "delete_last_hour"],
    ),
    (
        "store: no checkpoint after delete",
        "crates/core/src/store.rs",
        [("        tx.commit()?;\n        self.checkpoint()?;\n        Ok(report)", "        tx.commit()?;\n        Ok(report)")],
        ["-p", "kudu-core", "--test", "store", "delete_last_hour"],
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
        ["-p", "kudu-core", "--test", "crash", "--", "--test-threads=1"],
    ),
    (
        "store: migrations outside a transaction",
        "crates/core/src/store.rs",
        [("            let tx = self.conn.transaction()?;\n            tx.execute_batch(sql)?;", "            self.conn.execute_batch(sql)?;\n            let tx = self.conn.transaction()?;")],
        ["-p", "kudu-core", "--test", "store", "migrations"],
    ),
    (
        "store: wipe keeps the key",
        "crates/core/src/store.rs",
        [("pub fn wipe(path: &Path, keys: &dyn KeyProvider) -> Result<()> {\n    keys.delete()?;", "pub fn wipe(path: &Path, keys: &dyn KeyProvider) -> Result<()> {\n    let _ = keys;")],
        ["-p", "kudu-core", "--test", "store", "wipe_removes"],
    ),
    (
        "recorder: pause records",
        "crates/core/src/recorder.rs",
        [("        if self.paused_at(hb.ts)? {", "        if self.paused_at(hb.ts)? && false {")],
        ["-p", "kudu-core", "--test", "store", "pause_records_nothing"],
    ),
    (
        "recorder: retention keeps everything",
        "crates/core/src/recorder.rs",
        [("Ok(Some(self.store.prune_before(now - days as Ms * DAY_MS)?))", "Ok(Some(self.store.prune_before(now - (days as Ms + 7) * DAY_MS)?))")],
        ["-p", "kudu-core", "--test", "store", "retention"],
    ),
    (
        "segments: browser time counted when the browser is behind",
        "crates/core/src/segments.rs",
        [(".find(|(b, d)| *b == app && d.is_some())", ".find(|(b, d)| (*b == app || true) && d.is_some())")],
        ["-p", "kudu-core", "--test", "replay"],
    ),
    (
        "segments: overlaps after a backward jump counted twice",
        "crates/core/src/segments.rs",
        [("        if s >= max_end {", "        if true {")],
        ["-p", "kudu-core", "--test", "replay"],
    ),
    (
        "segments: idle counted as active",
        "crates/core/src/segments.rs",
        [("        } else if idle {", "        } else if false {")],
        ["-p", "kudu-core", "--test", "replay"],
    ),
    (
        "metrics: switches across idle",
        "crates/core/src/metrics.rs",
        [("if prev.end == s.start && prev.state.is_active_time() && identity(prev) != identity(s) {", "if prev.end <= s.start && identity(prev) != identity(s) && prev.state != State::Asleep {")],
        ["-p", "kudu-core", "--test", "replay"],
    ),
    (
        "metrics: focus blocks survive locks",
        "crates/core/src/metrics.rs",
        [("                    || matches!(s.state, State::Locked | State::Asleep)\n", "")],
        ["-p", "kudu-core", "--lib", "metrics::"],
    ),
    (
        "metrics: weekends count as working time",
        "crates/core/src/metrics.rs",
        [("let inside = if cfg.working_hours.weekdays[l.weekday as usize] {", "let inside = if true {")],
        ["-p", "kudu-core", "--test", "replay"],
    ),
    # ---- I2: Mac capture and the daemon ----
    (
        "privacy: browser windows keep their page",
        "crates/core/src/privacy/mod.rs",
        [("                if is_browser(&app_id) {", "                if false {")],
        ["-p", "kudu-core", "--test", "privacy", "browser_windows_fail_closed"],
    ),
    (
        "watcher: reads browser and excluded-app windows",
        "crates/watcher/src/core.rs",
        [("        let obs = if (self.cfg.skip_window)(&app.app_id) {", "        let obs = if false {")],
        ["-p", "kudu-watcher", "--lib", "core::"],
    ),
    (
        "watcher: sends app and window heartbeats while locked",
        "crates/watcher/src/core.rs",
        [("        if !self.recording() {\n            return;\n        }\n        if self.app.is_some() {", "        if self.app.is_some() {")],
        ["-p", "kudu-watcher", "--lib", "core::"],
    ),
    (
        "watcher: ignores the lock state at start",
        "crates/watcher/src/core.rs",
        [("        if os.screen_locked() == Some(true) {", "        if false {")],
        ["-p", "kudu-watcher", "--lib", "core::"],
    ),
    (
        "afk: idle not back-dated to the last input",
        "crates/watcher/src/afk.rs",
        [("        let at = self.evidence.max(self.floor).min(now);", "        let at = now;")],
        ["-p", "kudu-watcher", "--lib", "afk::"],
    ),
    (
        "afk: no bridging (pauses split, late idle leaves a gap)",
        "crates/watcher/src/afk.rs",
        [("        while to - t > self.step_ms {", "        while false {")],
        ["-p", "kudu-watcher", "--lib", "afk::"],
    ),
    (
        "afk: assertions not checked on the look that turns idle",
        "crates/watcher/src/core.rs",
        [("            && (self.afk.would_turn_idle(now.wall_ms, secs)", "            && (false")],
        ["-p", "kudu-watcher", "--lib", "core::"],
    ),
    (
        "assertions: keep-awake tools count as watching",
        "crates/capture-macos/src/assertions.rs",
        [("            && !KEEP_AWAKE_TOOLS.contains(&name.as_str())\n", "")],
        ["-p", "kudu-capture-macos", "--lib", "assertions::"],
    ),
    (
        "doc: edited ignores the close button",
        "crates/watcher/src/doc.rs",
        [("    if snap.close_button_edited == Some(true) {", "    if false {")],
        ["-p", "kudu-watcher", "--lib", "doc::"],
    ),
    (
        "doc: untitled ignores AXDocument",
        "crates/watcher/src/doc.rs",
        [("    if has_document {\n        return false;\n    }\n", "")],
        ["-p", "kudu-watcher", "--lib", "doc::"],
    ),
    (
        "clock: jumps not detected",
        "crates/watcher/src/clock.rs",
        [("        (delta.abs() >= self.threshold_ms).then_some(delta)", "        (delta.abs() >= self.threshold_ms).then_some(delta).filter(|_| false)")],
        ["-p", "kudu-watcher", "--lib", "clock::"],
    ),
    (
        "socket: any user may connect",
        "crates/daemon/src/server.rs",
        [("    peer_uid == own_uid\n", "    let _ = (peer_uid, own_uid);\n    true\n")],
        ["-p", "kudu-daemon", "--lib", "server::"],
        "unix",
    ),
    (
        "socket: readable by everyone",
        "crates/daemon/src/server.rs",
        [("std::fs::Permissions::from_mode(0o600)", "std::fs::Permissions::from_mode(0o666)")],
        ["-p", "kudu-daemon", "--test", "ipc", "private"],
        "unix",
    ),
    (
        "socket: data directory not private",
        "crates/daemon/src/paths.rs",
        [("std::fs::Permissions::from_mode(0o700)", "std::fs::Permissions::from_mode(0o755)")],
        ["-p", "kudu-daemon", "--test", "ipc", "private"],
        "unix",
    ),
    (
        "lock: a second daemon may open the store",
        "crates/daemon/src/lock.rs",
        [("        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };", "        let rc = 0;")],
        ["-p", "kudu-daemon", "--test", "ipc", "second_daemon"],
        "unix",
    ),
    (
        "daemon: no flush every 5 s",
        "crates/daemon/src/service.rs",
        [("        if now - self.last_flush >= self.cfg.flush_every_ms {", "        if false {")],
        ["-p", "kudu-daemon", "--lib", "service::"],
    ),
    (
        "daemon: lock doesn't flush at once",
        "crates/daemon/src/service.rs",
        [('                    SystemTransition::Lock => ("lock", true),', '                    SystemTransition::Lock => ("lock", false),')],
        ["-p", "kudu-daemon", "--lib", "service::"],
    ),
    (
        "daemon: reads don't flush first",
        "crates/daemon/src/service.rs",
        [("        if req.reads_data() {", "        if false {")],
        ["-p", "kudu-daemon", "--lib", "service::"],
    ),
    (
        "daemon: stopping loses the batch",
        "crates/daemon/src/service.rs",
        [("                self.flush(now_ms());\n                if let Some(rec) = self.rec.take() {", "                if let Some(rec) = self.rec.take().filter(|_| false) {")],
        ["-p", "kudu-daemon", "--test", "ipc", "stopping_flushes"],
    ),
    (
        "login item: not kept alive",
        "crates/daemon/src/launchd.rs",
        [("    <key>KeepAlive</key>\n    <true/>\n    <key>LimitLoadToSessionType</key>", "    <key>KeepAlive</key>\n    <false/>\n    <key>LimitLoadToSessionType</key>")],
        ["-p", "kudu-daemon", "--lib", "launchd::"],
        "macos",
    ),
    # ---- R1: the rename and the brand ----
    (
        "brand: a name typed outside the brand crate",
        "crates/daemon/src/paths.rs",
        [("pub use kudu_brand::{DB_FILE, LOCK_FILE, LOG_FILE, SOCKET_FILE};", f'pub use kudu_brand::{{LOCK_FILE, LOG_FILE, SOCKET_FILE}};\npub const DB_FILE: &str = "{brand("DB_FILE")}";')],
        ["-p", "kudu-brand", "--test", "names", "no_name_outside"],
    ),
    (
        "brand: a name hidden in a raw string (the plist template)",
        "crates/daemon/src/launchd.rs",
        [("    <key>RunAtLoad</key>\n", f"    <!-- {dev('bundle_id')} -->\n    <key>RunAtLoad</key>\n")],
        ["-p", "kudu-brand", "--test", "names", "no_name_outside"],
    ),
    (
        "brand: the old name left in a message",
        "crates/cli/src/main.rs",
        [('.ok_or("a daemon holds this store but isn\'t answering; stop it first")?;', f'.ok_or("a {brand("LEGACY_DISPLAY_NAME")} daemon holds this store but isn\'t answering; stop it first")?;')],
        ["-p", "kudu-brand", "--test", "names", "no_old_name"],
    ),
    (
        "brand test: the lexer misses raw strings",
        "crates/brand/tests/names.rs",
        [('let raw = matches!(word.as_str(), "r" | "br" | "cr");', "let raw = false;")],
        ["-p", "kudu-brand", "--test", "names", "the_lexer"],
    ),
    (
        "plist: the old label",
        "crates/daemon/src/launchd.rs",
        [("pub const LABEL: &str = ACTIVE.launchd_label();", "pub const LABEL: &str = kudu_brand::LEGACY_LABEL;")],
        ["-p", "kudu-daemon", "--lib", "launchd::"],
        "macos",
    ),
    (
        "status: the old install not named",
        "crates/cli/src/main.rs",
        [("        if found.any() {", "        if false {")],
        ["-p", "kudu-cli", "--test", "cli", "status_names"],
        "macos",
    ),
    (
        "migration: the old item deleted before the moved store is verified",
        "crates/daemon/src/migrate.rs",
        [("        // 4. The store, opened with the new item's key. Only then the old item goes.\n", "        // 4. The store, opened with the new item's key. Only then the old item goes.\n        let _ = old_keys.delete();\n")],
        ["-p", "kudu-daemon", "--lib", "migrate::"],
        "unix",
    ),
    (
        "migration: both stores exist, the old one moved anyway",
        "crates/daemon/src/migrate.rs",
        [("    if found.data && l.new_dir.exists() {", "    if false {")],
        ["-p", "kudu-daemon", "--lib", "migrate::"],
        "unix",
    ),
    (
        "migration: a failed step not undone",
        "crates/daemon/src/migrate.rs",
        [("        while let Some(u) = undo.pop() {", "        while let Some(u) = undo.pop().filter(|_| false) {")],
        ["-p", "kudu-daemon", "--lib", "migrate::"],
        "unix",
    ),
    (
        "migration: the old agent left running",
        "crates/daemon/src/migrate.rs",
        [("        if let Err(e) = ops.bootout(LEGACY_LABEL) {", "        if let Err(e) = Ok::<(), String>(()) {")],
        ["-p", "kudu-daemon", "--lib", "migrate::"],
        "unix",
    ),
    # ---- I3: Windows capture and the daemon on Windows ----
    (
        "pipe: any user may connect",
        "crates/daemon/src/win.rs",
        [("    !own_sid.is_empty() && peer_sid.eq_ignore_ascii_case(own_sid)\n", "    let _ = (peer_sid, own_sid);\n    true\n")],
        ["-p", "kudu-daemon", "--lib", "win::"],
        "windows",
    ),
    (
        "pipe: the default ACL (no security descriptor of its own)",
        "crates/daemon/src/server_windows.rs",
        [("            Some(&security.attrs),", "            None,")],
        ["-p", "kudu-daemon", "--test", "ipc", "private"],
        "windows",
    ),
    (
        "pipe: a second server may take the name",
        "crates/daemon/src/server_windows.rs",
        [("        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;\n", "")],
        ["-p", "kudu-daemon", "--test", "ipc", "private"],
        "windows",
    ),
    (
        "lock: a second daemon may open the store (Windows)",
        "crates/daemon/src/lock.rs",
        [("    match file.try_lock() {", "    match Ok::<(), std::fs::TryLockError>(()) {")],
        ["-p", "kudu-daemon", "--test", "ipc", "second_daemon"],
        "windows",
    ),
    (
        "supervisor: a crashed daemon waits two minutes",
        "crates/daemon/src/run_windows.rs",
        [("        return Duration::from_millis(250);", "        return Duration::from_secs(120);")],
        ["-p", "kudu-daemon", "--lib", "run::"],
        "windows",
    ),
    (
        "key: the Credential Manager target not the brand's",
        "crates/core/src/key.rs",
        [("            kudu_brand::ACTIVE.credential_target(&self.account)", "            self.account.clone()")],
        ["-p", "kudu-core", "--lib", "key::"],
    ),
    (
        "privacy: a Windows password manager not excluded",
        "crates/core/src/privacy/defaults.rs",
        [('    "keepassxc.exe",\n', "")],
        ["-p", "kudu-core", "--lib", "defaults::"],
    ),
    (
        "watcher: Windows writes macOS's buckets",
        "crates/capture-windows/src/lib.rs",
        [("    cfg.names = WatcherNames::WINDOWS;\n", "")],
        ["-p", "kudu-capture-windows", "--lib", "tests::"],
    ),
    (
        "doc (Windows): Office's Saved ignored",
        "crates/capture-windows/src/doc.rs",
        [("    if let Some(e) = snap.app_edited {", "    if let Some(e) = None::<bool> {")],
        ["-p", "kudu-capture-windows", "--lib", "doc::"],
    ),
    (
        "doc (Windows): Notepad's star ignored",
        "crates/capture-windows/src/doc.rs",
        [("    if STAR_EDITORS.contains(&app_id) && caption.starts_with('*') {", "    if false {")],
        ["-p", "kudu-capture-windows", "--lib", "doc::"],
    ),
    (
        "doc (Windows): untitled ignores the saved path",
        "crates/capture-windows/src/doc.rs",
        [("    if has_path {\n        return false;\n    }\n", "")],
        ["-p", "kudu-capture-windows", "--lib", "doc::"],
    ),
    (
        "doc (Windows): a OneDrive URL kept as a document path",
        "crates/capture-windows/src/doc.rs",
        [("    let path = snap.document.as_deref().and_then(local_path);", "    let path = snap.document.clone();")],
        ["-p", "kudu-capture-windows", "--lib", "doc::"],
    ),
    (
        "sleep (Windows): the display going off isn't sleep",
        "crates/capture-windows/src/power.rs",
        [("            self.display_off_since.get_or_insert(now);", "            let _ = now;")],
        ["-p", "kudu-capture-windows", "--lib", "power::"],
    ),
    (
        "idle (Windows): a display request behind a screen saver keeps the user active",
        "crates/capture-windows/src/power.rs",
        [("    display_required && !screen_saver", "    display_required")],
        ["-p", "kudu-capture-windows", "--lib", "power::"],
    ),
    # I2b: sleep as the first real day showed it, focus without a document, the WAL's size,
    # the status's disk line and `--day last`.
    (
        "sleep: a gap across a sleep counts as the timer running late",
        "crates/watcher/src/core.rs",
        [("            let awake = !(self.asleep || self.slept_since_tick);", "            let awake = true;")],
        ["-p", "kudu-watcher", "--lib", "core::tests::the_real_lid_close"],
    ),
    (
        "sleep: a missed wake never ends (not even at the unlock)",
        "crates/watcher/src/core.rs",
        [("    fn end_sleep_at_unlock(&mut self, now: Now) {\n        if self.asleep {", "    fn end_sleep_at_unlock(&mut self, now: Now) {\n        if false {")],
        ["-p", "kudu-watcher", "--lib", "core::tests::a_missed_wake"],
    ),
    (
        "sleep: a wake also ends the lock",
        "crates/watcher/src/core.rs",
        [("        self.asleep = false;\n        self.status.wakes += 1;", "        self.asleep = false;\n        self.screen_locked = false;\n        self.status.wakes += 1;")],
        ["-p", "kudu-watcher", "--lib", "core::tests::locked_then_asleep"],
    ),
    (
        "sleep: the core ends the lock at the wake",
        "crates/core/src/heartbeat.rs",
        [("            SystemTransition::Wake if self.asleep => {\n                self.asleep = false;", "            SystemTransition::Wake if self.asleep => {\n                self.asleep = false;\n                self.locked = false;")],
        ["-p", "kudu-core", "--test", "store", "a_real_lid_close"],
    ),
    (
        "focus: no window fallback (documents only)",
        "crates/core/src/metrics.rs",
        [("        (Some(app), Some(title)) if !title.is_empty() => Some(Subject::Window { app, title }),", "        (Some(app), Some(title)) if false => Some(Subject::Window { app, title }),")],
        ["-p", "kudu-core", "--lib", "metrics::"],
    ),
    (
        "focus: an empty title (a hidden page) is a window",
        "crates/core/src/metrics.rs",
        [("        (Some(app), Some(title)) if !title.is_empty() => Some(Subject::Window { app, title }),", "        (Some(app), Some(title)) => Some(Subject::Window { app, title }),")],
        ["-p", "kudu-core", "--lib", "metrics::"],
    ),
    (
        "focus: the window fallback ignores the title (the app alone)",
        "crates/core/src/metrics.rs",
        [("        (Some(app), Some(title)) if !title.is_empty() => Some(Subject::Window { app, title }),", "        (Some(app), Some(title)) if !title.is_empty() => Some(Subject::Window { app, title: \"\" }),")],
        ["-p", "kudu-core", "--lib", "metrics::"],
    ),
    (
        "focus: the core's fallback differs from the key's (replay)",
        "crates/core/src/metrics.rs",
        [("        (Some(app), Some(title)) if !title.is_empty() => Some(Subject::Window { app, title }),", "        (Some(app), Some(title)) if !title.is_empty() && !title.contains(\" - \") => Some(Subject::Window { app, title }),")],
        ["-p", "kudu-core", "--test", "replay"],
    ),
    (
        "focus key: no window fallback",
        "crates/fixtures/src/key.rs",
        [("                } if !t.is_empty() => Some(Subject::Window(app, t.as_str())),", "                } if false => Some(Subject::Window(app, t.as_str())),")],
        ["-p", "kudu-fixtures", "--lib", "hand_checked"],
    ),
    (
        "store: the default checkpoint (a 4 MB WAL)",
        "crates/core/src/store.rs",
        [("             PRAGMA wal_autocheckpoint = {WAL_AUTOCHECKPOINT_PAGES};\n", "")],
        ["-p", "kudu-core", "--test", "store", "the_wal_stays_small"],
    ),
    (
        "store: no journal size limit (a grown WAL stays grown)",
        "crates/core/src/store.rs",
        [("\n             PRAGMA journal_size_limit = {JOURNAL_SIZE_LIMIT_BYTES};\"", "\"")],
        ["-p", "kudu-core", "--test", "store", "the_wal_stays_small"],
    ),
    (
        "status: no disk line",
        "crates/cli/src/main.rs",
        [("    println!(\"exists: {exists}\");\n    println!(\"{}\", disk_line(&disk_use(&paths.db)));", "    println!(\"exists: {exists}\");")],
        ["-p", "kudu-cli", "--test", "cli", "status_reports_the_stores_disk_use"],
    ),
    (
        "day last: a day ends at midnight (the report after midnight names the wrong day)",
        "crates/cli/src/main.rs",
        [("    let latest = local(tz, now - DAY_ENDS_AT_HOUR * HOUR_MS).date;", "    let latest = local(tz, now).date;")],
        ["-p", "kudu-cli", "--bin", brand("BIN"), "tests::last_day"],
    ),
    # I4, Part 0: title churn.
    (
        "title: spinner glyphs kept",
        "crates/core/src/privacy/title.rs",
        [("&& (is_glyph_word(w) || is_percentage(w)))", "&& (false || is_percentage(w)))")],
        ["-p", "kudu-core", "--lib", "privacy::title"],
    ),
    (
        "title: unread counters kept",
        "crates/core/src/privacy/title.rs",
        [("                || (first && is_counter(w))", "                || (first && false)")],
        ["-p", "kudu-core", "--lib", "privacy::title"],
    ),
    (
        "title: percentages kept",
        "crates/core/src/privacy/title.rs",
        [("&& (is_glyph_word(w) || is_percentage(w)))", "&& (is_glyph_word(w) || false))")],
        ["-p", "kudu-core", "--lib", "privacy::title"],
    ),
    (
        "title: a counter at the end is stripped too (merges report (1) and report (2))",
        "crates/core/src/privacy/title.rs",
        [("                || (first && is_counter(w))", "                || ((first || last) && is_counter(w))")],
        ["-p", "kudu-core", "--lib", "privacy::title"],
    ),
    (
        "title: glyph words stripped anywhere, not only at a part's ends",
        "crates/core/src/privacy/title.rs",
        [("            if ((first || last) && (is_glyph_word(w)", "            if ((true) && (is_glyph_word(w)")],
        ["-p", "kudu-core", "--lib", "privacy::title"],
    ),
    (
        "title: the core doesn't normalise window titles",
        "crates/core/src/privacy/mod.rs",
        [("title: redact(&normalize_title(&w.title)).into_owned(),", "title: redact(&w.title).into_owned(),")],
        ["-p", "kudu-core", "--test", "churn"],
    ),
    (
        "fold: title churn never folds",
        "crates/core/src/heartbeat.rs",
        [("                            _ => Decision::Fold(ts),", "                            _ => Decision::Change(ts),")],
        ["-p", "kudu-core", "--test", "churn"],
    ),
    (
        "fold: a change of document folds too",
        "crates/core/src/heartbeat.rs",
        [("                && doc == doc2\n", "\n")],
        ["-p", "kudu-core", "--lib", "heartbeat::"],
    ),
    (
        "fold: a settled title starts late (when it settled, not when it appeared)",
        "crates/core/src/heartbeat.rs",
        [("                                        at: l.title_changed_at.max(l.event.start),", "                                        at: ts,")],
        ["-p", "kudu-core", "--lib", "heartbeat::"],
    ),
    (
        "fold: a waiting title never settles",
        "crates/core/src/heartbeat.rs",
        [("                                if since >= TITLE_SETTLE_MS {", "                                if false {")],
        ["-p", "kudu-core", "--lib", "heartbeat::"],
    ),
    # I4, Part 0: the reinstall.
    (
        "install: the running daemon isn't waited for (the 15 Oct I/O error)",
        "crates/daemon/src/launchd.rs",
        [
            ("    stop(&agent.label, Some(lock), STOP_TIMEOUT)?;\n    std::fs::write", "    let _ = (lock, launchctl(&[\"bootout\", &format!(\"{}/{}\", domain(), agent.label)]));\n    std::fs::write"),
            ("        if Instant::now() > deadline {\n            return Err(format!(\"launchctl bootstrap failed: {text}\"));", "        if true {\n            return Err(format!(\"launchctl bootstrap failed: {text}\"));"),
        ],
        ["-p", "kudu-cli", "--test", "install", "--", "--ignored"],
        "macos",
    ),
    (
        "launchd: stop doesn't wait for the old daemon's store lock",
        "crates/daemon/src/launchd.rs",
        [("                Ok(Some(_free)) => break,", "                _ => break,")],
        ["-p", "kudu-daemon", "--lib", "launchd::"],
        "macos",
    ),
    (
        "install: the key isn't checked as the daemon reads it",
        "crates/cli/src/main.rs",
        [("    approve_key_for_daemon(cli, &exe)?;\n", "    let _ = approve_key_for_daemon;\n")],
        ["-p", "kudu-cli", "--test", "install", "--", "--ignored"],
        "macos",
    ),
    # I4, Part A: the extension (its JavaScript is tested in Chrome for Testing: macOS here).
    (
        "extension: incognito tabs are described like any other",
        "extension/privacy.js",
        [("  if (tab.incognito) {\n    return { private: true };\n  }\n", "")],
        ["-p", "kudu-e2e", "--test", "browser", "--", "--ignored", "e2e_browser_2"],
        "macos",
    ),
    (
        "extension: the exclusion rules are never applied (not fetched)",
        "extension/background.js",
        [("...report(tab, s.rules) }", "...report(tab, []) }")],
        ["-p", "kudu-e2e", "--test", "browser", "--", "--ignored", "e2e_browser_3"],
        "macos",
    ),
    (
        "extension: no back-off while the daemon is off (a retry on every event)",
        "extension/background.js",
        [("  if (Date.now() < s.retryAt) {", "  if (false) {")],
        ["-p", "kudu-e2e", "--test", "browser", "--", "--ignored", "e2e_browser_5"],
        "macos",
    ),
    (
        "join: a browser's empty window title wins over its tab's title",
        "crates/core/src/segments.rs",
        [("                .filter(|t| !t.is_empty())\n", "")],
        ["-p", "kudu-core", "--lib", "segments::"],
    ),
    (
        "daemon: a tab is still extended after its browser left the front",
        "crates/daemon/src/service.rs",
        [("                st.live = false;", "                let _ = &st;")],
        ["-p", "kudu-daemon", "--test", "browser"],
    ),
    (
        "daemon: a private or excluded tab that came with its page isn't counted",
        "crates/daemon/src/service.rs",
        [("                    st.status.refused += 1;", "                    let _ = &st;")],
        ["-p", "kudu-daemon", "--test", "browser"],
    ),
    (
        "core: another extension's page (a password manager's vault) is kept",
        "crates/core/src/privacy/mod.rs",
        [("    EXTENSION_SCHEMES.iter().any(|s| url.starts_with(s))", "    !url.is_empty() && false")],
        ["-p", "kudu-core", "--lib", "privacy::"],
    ),
    (
        "core: a data: URL keeps its content",
        "crates/core/src/privacy/url.rs",
        [("    if CONTENT_SCHEMES.contains(&scheme.as_str()) {", "    if false {")],
        ["-p", "kudu-core", "--lib", "privacy::"],
    ),
    (
        "core: the extension's excluded flag is ignored",
        "crates/core/src/privacy/mod.rs",
        [("                if b.private || b.excluded {", "                if b.private {")],
        ["-p", "kudu-core", "--lib", "privacy::"],
    ),
    (
        "fold: a page's first title is taken for churn",
        "crates/core/src/heartbeat.rs",
        [("                            None if !l.opened_by_title && l.title_changed_at == l.event.start => {", "                            None if false => {")],
        ["-p", "kudu-core", "--lib", "heartbeat::"],
    ),
    (
        "registration: a browser that isn't installed gets the host",
        "crates/daemon/src/browsers.rs",
        [("    if app_dirs.iter().any(|dir| dir.join(b.mac_app).exists()) {", "    if !app_dirs.is_empty() {")],
        ["-p", "kudu-daemon", "--lib", "browsers::"],
    ),
    (
        "brand: the extension id doesn't match the manifest's key",
        "crates/brand/src/lib.rs",
        [("    extension_id: Some(\"ipgm", "    extension_id: Some(\"apgm")],
        ["-p", "kudu-daemon", "--lib", "native_host::"],
    ),
    (
        "tools: the browser counts before the page's tool",
        "crates/core/src/tools.rs",
        [("        seg.domain\n            .as_deref()\n            .and_then(|d| self.for_domain(d))\n            .or_else(|| seg.app.as_deref().and_then(|a| self.for_app(a)))", "        seg.app\n            .as_deref()\n            .and_then(|a| self.for_app(a))\n            .or_else(|| seg.domain.as_deref().and_then(|d| self.for_domain(d)))")],
        ["-p", "kudu-core", "--lib", "tools::"],
    ),
    # I5: contexts, activity types, the model's cache, the battery rule, the SHA-256 check.
    (
        "contexts: a domain rule beats a folder (precedence)",
        "crates/core/src/contexts/rules.rs",
        [("            hit.then(|| s(3, p.len()))?", "            hit.then(|| s(0, p.len()))?")],
        ["-p", "kudu-core", "--lib", "contexts::rules"],
    ),
    (
        "contexts: the model's answer beats a confirmed rule",
        "crates/core/src/contexts/classify.rs",
        [("match rules::context_of(input.rules, item, repo.as_ref()) {", "match rules::context_of(input.rules, item, repo.as_ref()).filter(|_| answer.is_none()) {")],
        ["-p", "kudu-core", "--lib", "contexts::classify"],
    ),
    (
        "contexts: the model replaces a sure table answer",
        "crates/core/src/contexts/classify.rs",
        [("                Some((a, _, Certainty::Sure)) => (Some(a), Source::Builtin),", "                Some((a, _, Certainty::Sure)) => match cached(MIN_P_FILL) {\n                    Some(m) => (Some(m), Source::Cache),\n                    None => (Some(a), Source::Builtin),\n                },")],
        ["-p", "kudu-core", "--lib", "contexts::classify"],
    ),
    (
        "contexts: the model is asked about generic titles",
        "crates/core/src/contexts/classify.rs",
        [("ask_activity: activity_open && !asked_activity && !generic,", "ask_activity: activity_open && !asked_activity,")],
        ["-p", "kudu-core", "--lib", "contexts::classify"],
    ),
    (
        "contexts: the neighbours reach across sittings",
        "crates/core/src/contexts/classify.rs",
        [("let before = (i > 0 && out[i - 1].stretch.sitting == sitting)", "let before = (i > 0)")],
        ["-p", "kudu-core", "--lib", "contexts::classify"],
    ),
    (
        "contexts: a sitting that disagrees still places its open stretches",
        "crates/core/src/contexts/classify.rs",
        [("(Some(v), Some(a)) if v != a => unanimous = false,", "(Some(v), Some(a)) if v != a => {}")],
        ["-p", "kudu-core", "--lib", "contexts::classify"],
    ),
    (
        "contexts: long interruptions are absorbed into a stretch",
        "crates/core/src/contexts/stretch.rs",
        [("if gap >= ABSORB_MS {", "if gap >= 10 * ABSORB_MS {")],
        ["-p", "kudu-core", "--lib", "contexts::stretch"],
    ),
    (
        "cache: an answer is never found again (the model asked twice)",
        "crates/core/src/store/contexts.rs",
        [("if let Some((asked, context, v, p_context, activity, p_activity)) = row {", "if let Some((asked, context, v, p_context, activity, p_activity)) = row.filter(|_| false) {")],
        ["-p", "kudu-classify", "--test", "sidecar", "a_title_seen_twice"],
    ),
    (
        "cache: one question per sighting, not per item",
        "crates/classify/src/job.rs",
        [("        match by_key.get(&key) {", "        match None::<&usize> {")],
        ["-p", "kudu-classify", "--test", "sidecar", "a_title_seen_twice"],
    ),
    (
        "cache: keeps the item's text, not a salted hash",
        "crates/core/src/store/contexts.rs",
        [("        h.finalize().to_vec()", "        let _ = h;\n        item_key.as_bytes().to_vec()")],
        ["-p", "kudu-core", "--test", "store", "cached_answers_keep_no_title"],
    ),
    (
        "battery: the model runs on a battery under the threshold",
        "crates/classify/src/power.rs",
        [("if percent < battery_min =>", "if percent < 1 =>")],
        ["-p", "kudu-classify", "--lib", "power::"],
    ),
    (
        "battery: the automatic job runs on battery",
        "crates/classify/src/power.rs",
        [('Err("on battery: the automatic job waits for mains power".into())', "Ok(())")],
        ["-p", "kudu-classify", "--lib", "power::"],
    ),
    (
        "battery: the CLI's job skips the power gate",
        "crates/cli/src/contexts_cmd.rs",
        [("    if let Err(why) = power::may_run(opts.trigger, power::current(), power::BATTERY_MIN_PERCENT) {", "    if let Err(why) = Ok::<(), String>(()) {")],
        ["-p", "kudu-cli", "--test", "label", "the_model_never_runs"],
        "unix",
    ),
    (
        "SHA-256: a model that doesn't match is kept",
        "crates/classify/src/model.rs",
        [("    if got != spec.sha256 {", "    if false {"), ("    if got != spec.sha256 {", "    if false {")],
        ["-p", "kudu-classify", "--lib", "model::"],
    ),
    (
        "sidecar: left running after its job",
        "crates/classify/src/job.rs",
        [("            report.sidecar = Some(sidecar.finish()?);", "            report.sidecar = None;\n            std::mem::forget(sidecar);")],
        ["-p", "kudu-classify", "--test", "sidecar", "the_sidecar_exits"],
        "unix",
    ),
    (
        "sidecar: run outside its sandbox",
        "crates/classify/src/model.rs",
        [('c.arg("-p").arg(SANDBOX_PROFILE).arg(program).args(args);', 'c.arg("-p").arg("(version 1)(allow default)").arg(program).args(args);')],
        ["-p", "kudu-classify", "--test", "sidecar", "no_network"],
        "macos",
    ),
    (
        "labels: kept when their events are deleted",
        "crates/core/src/store.rs",
        [('"DELETE FROM labels WHERE start_ms < ?2 AND end_ms > ?1",', '"DELETE FROM labels WHERE 0 AND start_ms < ?2 AND end_ms > ?1",')],
        ["-p", "kudu-core", "--test", "store", "deleting_a_range_takes_its_labels"],
    ),
    (
        "auto job: coming back doesn't restart the idle clock",
        "crates/daemon/src/service.rs",
        [("kudu_capture::AfkObs::Active => self.auto.idle_since = None,", "kudu_capture::AfkObs::Active => {}")],
        ["-p", "kudu-daemon", "--lib", "service::"],
        "unix",
    ),
    (
        "suggester: two repositories join one context",
        "crates/classify/src/suggest.rs",
        [("        if strong <= 1 {", "        if true {")],
        ["-p", "kudu-classify", "--lib", "suggest::"],
    ),
]


def read(path):
    """The file's text with LF line endings, and whether it had CRLF."""
    text = path.read_bytes().decode("utf-8")
    return text.replace("\r\n", "\n"), "\r\n" in text


def cargo_test(args):
    cmd = ["cargo", "test", "--quiet", *args]
    p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
    return p.returncode, p.stdout + p.stderr


def main():
    only = sys.argv[1] if len(sys.argv) > 1 else ""
    if only == "--check":
        stale = [m[0] for m in MUTATIONS if not all(o in read(ROOT / m[1])[0] for o, _ in m[2])]
        for n in stale:
            print(f"STALE   {n}")
        print(f"{len(MUTATIONS) - len(stale)}/{len(MUTATIONS)} mutations apply")
        sys.exit(1 if stale else 0)
    results = []
    skipped = []
    for m in MUTATIONS:
        name, rel, edits, args = m[:4]
        where = m[4] if len(m) > 4 else None
        if only and only not in name:
            continue
        if not runs_here(where):
            skipped.append(name)
            print(f"SKIP    {name} ({where} only)", flush=True)
            continue
        path = ROOT / rel
        raw = path.read_bytes()
        original, crlf = read(path)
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
            text = mutated.replace("\n", "\r\n") if crlf else mutated
            path.write_bytes(text.encode("utf-8"))
            code, out = cargo_test(args)
        finally:
            path.write_bytes(raw)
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
    print(f"\n{len(results) - len(bad)}/{len(results)} mutations caught", end="")
    print(f"; {len(skipped)} skipped (another OS's code)" if skipped else "")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
