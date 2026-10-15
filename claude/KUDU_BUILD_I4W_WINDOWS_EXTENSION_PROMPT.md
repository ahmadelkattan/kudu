# Kudu — build session I4w: the extension on Windows, a lighter native host, and a clean shutdown

## Context
Kudu is a local agent that understands how a person works across every app on their laptop. Its selling
points are safe, light, and above all your tools (`claude/KUDU_TOOL_LAYER.md`).

**I4 is done on `main`** (`docs/sessions/session_I4_browser_extension.md`, `docs/BROWSER_EXTENSION.md`).
- **Title churn is normalised**, and the reinstall is fixed.
- **A Manifest V3 extension** (Chrome, Edge, Brave, Arc) reports the active tab's URL, title and domain
  through native messaging. Private windows and excluded domains are dropped. The tool registry and
  `kudu tools` exist.
- **All of that is proven on the Mac.** Its Windows code (host registration under HKCU, the pipe relay)
  **was never compiled**.

**One budget miss is yours to fix:**
- With the extension, Chrome used 1.32% of one core against 1.07% without it: about 20 ms of Chrome's work
  per message.
- The cause is mostly starting the full `kudu` binary for each message.
- The decision (Ahmad, 16 Oct): **a small dedicated host binary plus debouncing in the extension.** The
  service worker stays asleep between events, and there is no held connection.

This laptop is Ahmad's father's: the same machine, rules and Remote Control setup as I3b
(`docs/sessions/session_I3b_windows_ui.md`). Kudu Dev is installed there and recording his normal use.

## Running unattended, and this laptop's rules (as in I3b)
- Don't stop to ask; log decisions.
- **No admin rights and no dialogs.** Never lock, sleep, sign out or restart.
- **One session at a time.** Stop if another session is working in `C:\dev\kudu`.
- **Never change, move or close his files or windows.** UI tests wait for 3 minutes without input and stop
  if input arrives.
- **Browsers in tests use temp profiles,** never his Edge or Chrome profile.
  - Branded Chrome refuses `--load-extension`, so automated tests use **Chrome for Testing**, downloaded
    per-user.
  - His real Edge gets the extension by hand: Ahmad loads it over remote desktop, from the checklist you
    write.
- **Kudu Dev stays installed and running at the end.**
  - Upgrading it means `kudu install` from the new build. The supervisor and login item must survive it.
  - Check `kudu status` before and after.
- **Git:** `git pull` on `main`, then work on `win/i4w`. Push only that branch, and never force-push.
  - If workflow changes are refused, write them as a patch.

## Read first
- `claude/SOLO_BUILD_PLAN.md`
- `docs/sessions/session_I4_browser_extension.md`, `docs/BROWSER_EXTENSION.md`
- `docs/sessions/session_I3b_windows_ui.md`, `docs/WINDOWS_SIGNALS.md`

## Part 0: build here
`cargo build --workspace` and `cargo test --workspace` on this laptop. Fix every Windows compile and test
failure in I4's code.

## Part A: a light native host
1. **A small `kudu-host` binary** for native messaging, named from `crates/brand`.
   - It reads one message, relays it to the daemon over its pipe or socket, answers, and exits.
   - It links nothing it doesn't need (no store, no SQLCipher, no capture), so it starts in a few
     milliseconds.
   - The host manifests on both OSes point to it, and `kudu install` and `kudu uninstall` manage it.
2. **Debouncing in the extension:**
   - A title change on the same tab and URL is sent at most once every 2 s, latest value wins.
   - A tab switch or URL change is sent at once.
   - The service worker still sleeps between events.
3. **Measure the browser again**, with I4's workload (a tab switch every 10 s, a title change every 30 s,
   30 minutes): Chrome for Testing with the extension against without it.
   - Target: the difference is within noise.
   - Report the host's start time and memory.
   - If it still misses, explain why rather than loosen the target.
4. **The Mac side must still build and pass its unit tests.** Its live check comes in the next Mac
   session: note it.

## Part B: the extension on Windows
1. `kudu install` registers the host for Edge and Chrome (and Brave if installed) under `HKCU`. `kudu
   uninstall` removes the keys.
2. **I4's live tests in PowerShell**, with Chrome for Testing and temp profiles:
   - tab events land in under 2 s;
   - incognito never lands;
   - an excluded banking domain never lands (database, WAL, raw bytes);
   - URL normalisation;
   - the daemon off, then back;
   - the join replaces "page hidden".
3. **His real Edge:** write the exact steps for Ahmad to do over remote desktop:
   - `edge://extensions` → Developer mode → Load unpacked → `C:\dev\kudu\extension`;
   - how to check that tab lines appear in `kudu probe --all`.

## Part C: two Windows notes from earlier sessions
1. **A clean flush at shutdown.**
   - Handle `WM_QUERYENDSESSION` and `WM_ENDSESSION` in the daemon's message window. Flush and log a
     clean stop, so a Windows Update restart loses nothing.
   - Test it with injected messages.
2. **Office's share of the budget.** A 20-minute run with Word and Excel documents (temp files, through
   COM) open and edited in the workload. Report the daemon's numbers next to I3b's.

## Tests
Everything from I1 to I4 passes on Windows, with clippy, fmt, `cargo deny` and the secret check clean.
Add mutations for the debounce, the host relay and the shutdown flush.

## Output
1. **Commits on `win/i4w`, pushed.**
2. **`docs/sessions/session_I4w_windows_extension.md`:**
   - each test, pass, fail or skipped (with why);
   - the browser budget before and after the light host;
   - the Office numbers;
   - decisions;
   - the state Kudu Dev was left in;
   - **Ahmad's steps:**
     - load the extension in his father's Edge;
     - check it with the probe;
     - his own Mac steps after merging: reinstall, reload the extension.
