# Kudu — build session I3b: the Windows UI tests, a real budget hour, and leaving Kudu running

## Context
**I3 is done** on `win/i3`. Its report is `docs/sessions/session_I3_windows_capture.md`, and the signal table
is `docs/WINDOWS_SIGNALS.md`. It built:
- Windows capture, the named pipe, Credential Manager and the supervised login item;
- 161 tests, with the mutation check at 56/56.

**Three things are left:**
1. **Tests 1–5 were skipped.** An OLED-care screen saver held the screen all session, so no window could come
   forward.
2. **The 60-minute budget had no workload.** The hour was idle.
3. **Kudu was uninstalled at the end.** This laptop is my father's, and he's fine with Kudu running on it. It
   should stay installed: his normal use is our Windows real-day data.

The machine, the toolchain and Remote Control are as I3 described. I steer from my phone, so group commands
where that's sensible.

## Before you start (check, don't change)
- **No screen saver may be active.** I'll have switched off the OLED-care screen saver and set Windows' screen
  saver to None for this session.
  - Check both: the screen-saver setting, and whether a `.scr` or OLED-care process is running.
  - If either is still on, stop and tell me exactly what to switch off. Don't change it yourself.
- **One session at a time:** stop if another session is working in `C:\dev\kudu`.

## Git
- `git fetch`. If `main` already contains I3, branch `win/i3b` from `main`; otherwise from `origin/win/i3`.
- Commit as you go and push only `win/i3b`. Never push to `main` and never force-push.
- If `.github/workflows/` changes are refused again (the token's scope), leave them out and write them as a
  patch, as I3 did.

## The rules for this laptop
- Same as I3, except that UI tests start after **3 minutes** without input, not 10, and still stop if input
  arrives. I'll make sure nobody uses it while this runs.
- Never change, move or close my father's files or windows.
- Browsers use temp profiles.
- **Notepad:** use the real Windows 11 Notepad only if it has no saved session tabs (check its `TabState`
  folder). Otherwise keep I3's stand-in window and say so.
- Close only what you open. Office documents close through COM without saving.

## What to do
1. **Rerun tests 1–5** with `scripts\e2e-windows.ps1`: app switches, document states, excluded apps, browsers
   fail closed, and redaction live. Fix what fails, and update `docs/WINDOWS_SIGNALS.md`.
2. **Rerun the 60-minute budget with the real workload:**
   - an app switch about every 6 s across the test apps;
   - typing into a test document;
   - a temp-profile browser left open on a page;
   - then 15 minutes with no input, with idle starting at 5 minutes.

   Targets: under 0.5% of one core on average and under 30 MB, plus context switches a second. Compare with
   I3's idle hour and with the Mac's numbers.
3. **Rerun test 10** (other apps not made heavier) with the workload running.
4. **Leave Kudu Dev installed and running for my father's normal use.**
   - Run `kudu install`, check `kudu status` is healthy, and confirm the login item and the supervisor survive
     one `taskkill /F`.
   - Delete your temp files and fixtures, and nothing else.
5. **If Word offers to start in safe mode** (after I3 ended two stray Word instances), note it. Don't answer
   it.

## Output
1. Commits on `win/i3b`, pushed.
2. **`docs/sessions/session_I3b_windows_ui.md`**:
   - each test, pass, fail or skipped (with why);
   - the budget numbers with the workload, next to I3's idle hour;
   - decisions you made;
   - Kudu's state as you left it, with `kudu status` output.
   - **The remote real-day check:** the exact commands I run on this laptop (over Remote Control or remote
     desktop) after a day of his normal use, to print the day's budget and metric totals for
     `docs/dogfood.md`. Also how to uninstall and wipe, if ever needed.
   - **A reminder for me** to turn the OLED-care screen saver back on.
