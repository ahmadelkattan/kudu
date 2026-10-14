# Kudu — build session I3: Windows capture and the daemon

## Context
I'm building **Kudu**, a local agent that understands how a person works across every app on their laptop.
Two promises decide whether anyone installs it:
- **Safe:** nothing leaves the laptop by default.
- **Light:** the always-on part costs close to nothing in CPU, memory and battery.

**I1, I2 and R1 are done** (`docs/sessions/`).
- **I1** built the core: event model, encrypted store, privacy rules, metrics, persona weeks and the budget
  harness.
- **I2** made capture real on macOS: `kudu daemon`, the socket, the login item and `kudu probe`. On the old
  Mac it runs at 0.04% of one core and 9 MB, with under 1 wakeup a second.
- **R1** renamed everything to Kudu and put every name in `crates/brand`.
- 155 tests pass, and the mutation check catches all 53 deliberate breakages.

**I3 makes it real on Windows**, with the same watchers, the same daemon and the same two promises.

## This laptop
- **It's my father's laptop**, in another city. He's fine with Kudu being built and tested on it, and with
  it running there afterwards. Most of my customers are on Windows, so this is the reference Windows
  machine.
  - Windows 11 Home 26H2 (build 26300), Intel Core Ultra 9 285H, 31 GB, x64.
  - Office (Word, Excel, PowerPoint) is installed.
- **It's set up for us.**
  - The repo is at `C:\dev\kudu`.
  - Installed: Rust 1.99 (MSVC), VS 2022 Build Tools, Strawberry Perl (`OPENSSL_SRC_PERL` is set) with
    its NASM, Git, the GitHub CLI (signed in with a token for this repo only), and long paths.
  - Smart App Control is off.
  - On a check run, the core tests passed. A cold `cargo build --workspace` took about 10 minutes.
- **I steer this session from my phone through Remote Control.** Every command that needs approval waits
  for me, so group work into fewer, longer commands where that's sensible.
- **It's a fast machine.** Its budget numbers will flatter us. Report them anyway, and say so.

## Running unattended
- **Don't stop to ask.** When a choice comes up, make the reasonable one, write it under "Decisions I made"
  in the report, and carry on.
- **Nothing may wait on a dialog, and nothing may need admin rights.**
  - No UAC prompt, no elevation, no system-wide installs, no changes to Windows settings.
  - If you need a tool, install it per-user. For example, if Python is missing for the mutation check,
    use `winget install --scope user ...`. If that would prompt, run the check in CI instead.
- **Never lock the screen, sleep the laptop, sign out or restart it.** Test lock and sleep with injected
  events.
- **Stop only if** `docs/sessions/session_R1_kudu_rename.md` isn't in the repo after `git pull`. That means
  R1 isn't pushed yet.

## My father's laptop: the rules
1. **Work in `C:\dev\kudu`, its `target\`, and temp folders you create.**
   - Never change, move, delete or close his files, documents or windows.
   - Don't rely on his apps' state either. His OneDrive and browser profiles stay as they are.
2. **Browsers in tests run with a fresh temporary profile** (`--user-data-dir=<temp>`). That keeps the
   planted pages away from his history and keeps the tests repeatable. The same goes for anything else
   that has a profile.
3. **UI tests start only after 10 minutes without any input, and stop if input arrives.** He may be using
   the laptop, and a test must never type into his window.
   - They close only the windows they opened.
   - They close Office documents through COM without saving (`Close(SaveChanges:=False)`) and quit the
     instances they started.
   - Windows 11 Notepad restores its tabs: leave no Notepad tabs or session state behind.
4. **The daemon records his real activity while it runs, and that's welcome**: it's real Windows data.
   - Reports may use his app names and aggregate numbers.
   - Keep his window titles and file names out of anything committed to the repo.
5. **Nothing leaves the laptop** except `git push` to the branch and `gh` reading CI.
6. **At the end, leave Kudu Dev installed and running for his normal use**, with the login item in place,
   so later sessions find it and his days become real Windows data.
   - Delete your temp folders and test fixtures.
   - Make sure `kudu status` reports it healthy.
   - Put the uninstall and wipe commands in the report.
7. **One session at a time on this laptop.** If another session is already working in `C:\dev\kudu`,
   stop and say so.

## Git
- Start with `git pull` on `main`, then work on a new branch, `win/i3`.
- Commit as you go, and push only `win/i3`, with `git push origin win/i3`.
- Never push to `main` and never force-push. I merge on the Mac.

## Read first (in `C:\dev\kudu`)
- `claude/SOLO_BUILD_PLAN.md`, the plan
- `docs/sessions/session_I2_mac_capture.md`, especially "Decisions I made" and "What I3 should start with"
- `docs/sessions/session_R1_kudu_rename.md`, especially "What I3 should start with"
- `docs/EVENTS.md`, `docs/METRICS.md`, `docs/MACOS_SIGNALS.md`, `docs/BRAND.md`

## Part 0: CI and the build here
1. **Read the latest CI runs** with `gh run list`, then `gh run view --log-failed`. Check three things:
   - R1's Windows fix (`9accd20`) built;
   - the release budget build passed with I2's Strawberry Perl fix (`8a35e5c`);
   - R1's brand scans pass on a Windows checkout (CRLF).

   Fix whatever failed.
2. **Here, on this laptop:** run `cargo build --workspace` and `cargo test --workspace` (ignored tests stay
   ignored), and fix what fails.

## Decisions already made (don't reopen them)
1. **Same shape as the Mac.**
   - One `kudu` binary, with `kudu daemon` as the daemon.
   - While the daemon runs, only it opens the store, and the CLI goes through IPC.
   - Flush every 5 s, and at once on lock, sleep, pause, quit and any IPC read.
2. **IPC is a named pipe**, `kudu_brand::ACTIVE.windows_pipe(<user SID>)`.
   - Its ACL allows the current user only (plus SYSTEM if Windows needs it).
   - The server checks the client's user SID and refuses any other.
   - It speaks the same JSON lines (`proto.rs` is OS-free).
   - One daemon per store, enforced with the same lock.
3. **The key lives in Credential Manager**, with `ACTIVE.credential_target(account)` as the explicit
   target. The data folder comes from `paths::data_dir` (`%APPDATA%\Kudu Dev`).
4. **The login item is per-user, with no admin rights.**
   - The daemon starts at sign-in and is back within seconds after a crash. That's the KeepAlive
     equivalent: choose how (a `HKCU\...\Run` entry plus a minimal restart, a per-user scheduled task if it
     needs no elevation, or something else) and justify it.
   - `kudu install` and `kudu uninstall` manage it.
5. **Capture without injection or input hooks.**
   - Foreground changes come from `SetWinEventHook` (`EVENT_SYSTEM_FOREGROUND`, title changes), out of
     context. No DLL goes into other processes.
   - The app id is the exe name, lowercased (`EVENTS.md`), from `QueryFullProcessImageNameW`.
   - The title comes from `GetWindowTextW`.
   - **No** `SetWindowsHookEx` keyboard or mouse hooks, ever. Idle comes from `GetLastInputInfo`.
6. **Be gentle with other apps.**
   - No UI Automation or MSAA calls on browser or Electron windows. In Chromium those can switch on its
     heavy accessibility mode.
   - Elsewhere, read only shallow properties of the focused window.
   - Office's document path and saved flag come through COM (Word `ActiveDocument`, Excel
     `ActiveWorkbook`, PowerPoint `ActivePresentation`: `FullName`, `Saved`). Calls run with a timeout, so
     a busy Office or an open modal dialog can't stall the daemon.
7. **Browsers fail closed**, exactly as on the Mac: app time only, shown as "<browser> — page hidden", never
   a title or URL. `chrome.exe`, `msedge.exe`, `firefox.exe` and the others are already on the list.
8. **Idle comes after 5 minutes without input**, back-dated to the last input. It doesn't count as idle
   while a display-required power request is active (a call or a video). Find a way to read that without
   admin rights (for example `CallNtPowerInformation(SystemExecutionState)`). If there's none, say so.
9. **Lock, sleep and time.**
   - Lock and unlock come from `WTSRegisterSessionNotification`. The state at start is read with
     `WTSQuerySessionInformation`.
   - Sleep and wake come from power notifications. **This laptop probably uses Modern Standby**, where
     classic suspend messages may not arrive: find what works (`RegisterSuspendResumeNotification`, the
     display-state power setting) and document it.
   - Clock jumps and time-zone changes are handled as on the Mac.
   - A message-only window on its own thread receives all of these.
10. **Excluded apps on Windows.** Make sure the default list covers the Windows exe names of password
    managers (1Password, Bitwarden, KeePassXC, KeePass, Dashlane, LastPass, NordPass, Proton Pass and so
    on).
11. **PowerShell scripts read every name from `kudu brand --json`.** The brand scan checks `.ps1` files.
12. **Unsigned dev builds are fine here.**
    - Note in the report what a real user with Smart App Control on would hit; signing is for the alpha.
    - Don't add Defender exclusions: they need admin.

## What to build
1. **`crates/capture-windows`**, implementing `kudu_capture::Watcher`. First lift the pure, tested parts of
   `capture-macos` (`core.rs`, `afk.rs`, `clock.rs`, `doc.rs`) into a shared crate, so both OSes share them.
2. **The daemon on Windows:** the named pipe, the login item, `kudu install`, `uninstall`, `status` and
   `probe`, and the restart after a crash.
3. **Edited and untitled flags, per app.** Find what's reliable and record it in `docs/WINDOWS_SIGNALS.md`:
   - Notepad, Word, Excel and PowerPoint;
   - VS Code and Cursor, if installed;
   - Explorer, Edge and Chrome (browsers stay hidden).

   Candidates: Office COM `Saved`, title markers (`*`, `●`) and the untitled name in the system's language.
4. **The budget harness on Windows**, attached to a pid. It reports:
   - CPU, average and p95, as % of one core;
   - private bytes and working set;
   - **context switches per second**, the best wakeup proxy without admin rights (say what you used);
   - SQLite page writes.
5. **The CI Windows job builds a dev artifact** (`kudu.exe` and a per-user install script, zipped) and
   uploads it.

## The tests (this is the deliverable)
Each test must fail on a broken design. Unit tests run anywhere. The live tests run only on this laptop,
behind `#[ignore]` and `scripts\e2e-windows.ps1`, using fixture files with **planted strings**.

1. **App switches:** PowerShell activates Notepad, Explorer, Word and Edge in turn. Each app event lands
   with the right exe within 2 s.
2. **Document state** in Notepad, Word and Excel:
   - new → untitled;
   - type → edited;
   - save to a temp path → that path, not edited;
   - type again → edited;
   - close without saving.

   Record each app's result in `WINDOWS_SIGNALS.md`.
3. **Excluded apps:** a small test window whose exe is named like an excluded password manager, with a
   planted title. No stored event names it, its title isn't in the file, and the time counts as excluded.
4. **Browsers fail closed:** Edge, and Chrome if installed, each with a temp profile, open a local page with
   a planted title. The title and URL are never stored (decrypted pages, WAL, raw bytes), and the time lands
   as "page hidden".
5. **Redaction live:** a document whose file name holds an email address and a card-like number lands
   redacted.
6. **Lock and sleep, injected:** nothing is recorded while "locked" or "asleep", and recording resumes
   after.
7. **Crash and restart:** `taskkill /F` the daemon. It comes back, the store passes its integrity checks,
   and at most 5 s is lost.
8. **IPC:**
   - the pipe's ACL is right;
   - a client with another SID is refused (unit test on the check);
   - a pause through IPC records nothing.
9. **Budget, 60 minutes** (needs the laptop idle). The workload:
   - an app switch about every 6 s across the test apps;
   - typing in Notepad;
   - a temp-profile browser left open on a page;
   - then 15 minutes with no input, with idle starting at 5 minutes.

   Targets for the daemon: **under 0.5% of one core on average, under 30 MB**. Report context switches a
   second, and the public promise of 1% and 100 MB. If it misses, explain why rather than loosen the
   target.
10. **It doesn't make other apps heavier.** Compare Edge (temp profile), and any installed Electron app,
    over 5 minutes with the daemon running and with it stopped. Check that Chromium's accessibility mode
    stayed off (`edge://accessibility`).
11. **Everything from I1, I2 and R1 still passes on Windows**, including the brand scans and the mutation
    check. Add mutations for what you build.

## Rules
- **No secrets in source.**
- **Subagents:** up to three for disjoint work, for example the budget harness while you write the
  watchers. Use `mechanic-sonnet` for mechanical work. You own the watcher design, the daemon and the
  privacy behaviour.
- **Out of scope:** the browser extension (I4), contexts and AI (I5), any UI beyond the CLI, MCP,
  licensing, code signing and a real installer. Note anything you're tempted to start instead.

## Output
1. Committed code on `win/i3`, pushed. The README gets a Windows section: build, install, probe, the e2e
   and budget scripts.
2. `docs/WINDOWS_SIGNALS.md`.
3. **`docs/sessions/session_I3_windows_capture.md`**:
   - **What is proven:** each test, pass, fail or skipped (with why), and how you know it can fail.
   - **What is assumed and not yet proven**, including CI.
   - **Decisions I made**, each with its reason.
   - **Budget numbers** on this laptop, with the caveat that it's fast.
   - **State left behind:** Kudu Dev installed and running, temp files gone, and `kudu status` output.
   - **The real-day check for this laptop**, for me to run remotely after a day of his normal use: the
     commands that print the day's budget and metrics, what to paste into `docs/dogfood.md`, and how to
     uninstall and wipe if ever needed.
   - What I4 (the extension, Mac and Windows) should start with.
