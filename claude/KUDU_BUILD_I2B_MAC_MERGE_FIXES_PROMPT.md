# Kudu — build session I2b: merge Windows, then fix what the first real day showed

## Context
Kudu is a local agent that understands how a person works across every app on their laptop. Two promises
decide whether anyone installs it:
- **Safe:** nothing leaves the laptop by default.
- **Light:** the always-on part costs close to nothing.

A third pillar, "above all your tools", is described in `claude/KUDU_TOOL_LAYER.md`.

**Done so far:**
- **I1, I2 and R1** are on `main`.
- **I3 and I3b (Windows capture)** are on `win/i3b`, not merged. `win/i3b` was branched from `win/i3`, so it
  holds both. Their reports are `docs/sessions/session_I3_windows_capture.md` and
  `docs/sessions/session_I3b_windows_ui.md`.
  - All ten Windows e2e tests pass, and the budget passes under a real workload.
  - Kudu Dev now runs on the Windows laptop.
- **Ahmad's first real day** on this Mac ran from 14 Oct, 20:00, with Kudu Dev installed from R1's build.
  - His notes are in `docs/dogfood.md`.
  - The budget passed: 0.053% of one core, 6.6 MB and 0.96 wakeups a second.
  - Locking was recorded correctly.

This session does two things: it verifies `win/i3b` on macOS and merges it, then it fixes what the real
day showed.

## Running unattended
- **Don't stop to ask.** Make the reasonable choice, log it under "Decisions I made", and carry on.
- **Nothing may wait on a dialog.**
- **Don't reinstall, restart or stop Kudu Dev.** It's recording Ahmad's days, and a rebuilt binary makes the
  Keychain ask for approval.
  - You may read its data through the CLI over IPC (`kudu status`, `kudu timeline`, `kudu metrics`).
  - Ahmad reinstalls at the end, with the steps you write.
- **Never lock, sleep or log out the Mac.** Use injected events.
- Don't push and don't touch the remote. Ahmad pushes.
- Stop only if `claude/` is missing.

## Read first
- `claude/SOLO_BUILD_PLAN.md`, especially Status and the "light" promise's disk rule
- `docs/sessions/session_R1_kudu_rename.md`
- `docs/sessions/session_I3_windows_capture.md` and `docs/sessions/session_I3b_windows_ui.md` (on `win/i3b`)
- `docs/dogfood.md`, `docs/EVENTS.md`, `docs/METRICS.md`

## Part A: verify `win/i3b` on macOS and merge it
1. `git fetch`, then check out `win/i3b`.
2. Apply `docs/sessions/session_I3_ci_workflow.patch` and commit it. This is the CI change I3 couldn't push:
   cached builds, macOS jobs only on `main` or manual runs, and no CI for `win/*`. If I3b left another
   workflow patch, apply that too.
3. On this Mac, run:
   - `cargo test --workspace`;
   - `cargo clippy --workspace -- -D warnings`;
   - `cargo deny check`;
   - `python3 scripts/mutation-check.py`.

   Fix any macOS breakage from I3's move of the watcher core into `crates/watcher`. I3's report lists the
   five places it touched, and I3b changed the install path (the supervisor no longer inherits handles).
4. Merge `win/i3b` into `main` with `--no-ff`. `docs/dogfood.md` exists only on `main`: keep it. Use `[skip ci]` in commit messages until the CI patch is on
   `main`.

## Part B: fix what the first real day showed (on `main`, after the merge)
1. **Sleep wasn't recorded.**
   - The Mac went to sleep on its own (lid or idle, not the Apple menu) on the night of 14 Oct.
   - `asleep` shows 0:00, but the watcher's longest tick gap was 2 h 14 m.
   - Read the real timeline (`kudu timeline --day 2026-10-14` and `--day 2026-10-15`) and the daemon's log.
     Find out why `willSleep` / `didWake` weren't recorded. Candidates: sleep while already locked,
     notifications not reaching a LaunchAgent's run loop, dark wakes, display sleep before system sleep.
   - Fix it, and add a test with the real order of events (lock → display sleep → system sleep → wake →
     unlock).
   - Then check the pulse and jitter assumptions against the real watcher stats: 12,690 ticks, 4 late, and
     that longest gap.
2. **Focus blocks need a document.**
   - 66 minutes in the Claude desktop app counted as no focus, because its windows have no document.
   - Define a fallback in `docs/METRICS.md` for apps without documents (chat apps, Terminal): continuous
     time in the same app and window counts as focus, with the same interruption rule. Choose the details
     and justify them.
   - Update the metric, the fixtures' independent answer keys and the tests together.
3. **Disk.** On 15 Oct `kudu.db` was 92 KB, but `kudu.db-wal` was 3.9 MB.
   - Keep the WAL small after checkpoints (for example with `journal_size_limit`), without breaking crash
     safety or adding wakeups.
   - Add the data folder's size to `kudu status`.
4. **A nightly dogfood command.** Ahmad's first manual copy and paste went wrong.
   - Add `scripts/dogfood-macos.sh [day]`. It appends a dated section to `docs/dogfood.md` with: status,
     metrics and the last 40 timeline lines for that day, disk use, and, with `--budget`, the 10-minute
     budget run.
   - The day defaults to the last day with activity, so running it after midnight still reports the right
     day.
5. **The README's alias line breaks**, because the path contains a space. Fix it:
   `alias kudu='"$HOME/Applications/Kudu Dev.app/Contents/MacOS/kudu"'`.
6. **Notes for later sessions:** don't build these, add them to the report.
   - On Windows, the daemon writes no clean-stop line when Windows restarts or shuts down. Up to about 5 s
     can be lost; it needs `WM_QUERYENDSESSION` / `WM_ENDSESSION` handling and a flush.
   - Office's share of the Windows budget is still unmeasured.
   - The Claude desktop app's window title is only "Claude", with no conversation title. The tool layer
     needs another source. Claude is Electron, so a deep Accessibility read is out.
   - Ahmad browses in Safari, which stays "page hidden" until a Safari extension exists.

## Tests
- Everything from I1 to I3 still passes on macOS, and the mutation check stays at 100% on this Mac.
- Add mutations for the sleep fix and the focus fallback.
- A budget smoke run of a test daemon (not Ahmad's), next to R1's numbers.

## Output
1. Commits on `main`: the merge, then Part B. Not pushed.
2. **`docs/sessions/session_I2b_mac_merge_fixes.md`**:
   - Part A results;
   - each fix, with how it's tested and how the test can fail;
   - decisions;
   - budget;
   - **Ahmad's steps:**
     - push;
     - reinstall Kudu Dev from the new build (`scripts/install-macos.sh`, then **Always Allow** at the
       Keychain prompt);
     - check `kudu status` and that Accessibility is still granted;
     - use `scripts/dogfood-macos.sh` from tonight on.
