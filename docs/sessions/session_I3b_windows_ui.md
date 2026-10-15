# Session I3b: the Windows UI tests, a real budget hour, and leaving Kudu running

15 October 2026, 00:30–03:45 (laptop time), on the reference Windows laptop (Windows 11 Home 26H2,
build 26300, Intel Core Ultra 9 285H, 16 logical CPUs, Microsoft 365 apps 16.0.20430), unattended,
steered through Remote Control. Branch `win/i3b`, from `origin/win/i3` (`main` doesn't contain
I3 yet).

**Headline.**
- **Tests 1–5 pass with the screen awake.** All ten Windows e2e tests passed in one run with the
  final code. Getting there took four test fixes (below), and no product change.
- **Budget, 60 minutes under a real workload** (443 app switches, 111 bursts of typing, a
  fresh-profile Edge, then 15 quiet minutes): **0.031% of one core, a 13.7 MB working set
  (2.8 MB private), 5.5 context switches a second**. Inside the targets (0.5%, 30 MB), with 16×
  and 2× to spare.
- **Test 10 under load:** Edge's tree used 0.07% of one core with no daemon and 0.04% with one.
  "Web accessibility" was off before and after.
- **Kudu Dev is installed and recording for the owner's normal use.** It already survived two
  Windows Update restarts: at the real sign-in, the Run key started the supervisor, which I3
  could never test. `taskkill /F` → back in 1.27 s.
- **One product bug found and fixed:** `kudu install` hung any script that read its output. The
  supervisor inherited the caller's pipe. Test 7b now runs `install` that way. It fails on the
  old code and passes on the fix.

## Before starting (checked, not changed)

| check | result |
|---|---|
| Windows screen saver | **None**: no `SCRNSAVE.EXE` under `HKCU\Control Panel\Desktop`, `SPI_GETSCREENSAVEACTIVE` 0 |
| a screen saver running | **no**: `SPI_GETSCREENSAVERRUNNING` 0, input desktop `Default`, no `.scr` process. ASUS's `AsusOLEDShifter.exe -EnableShifter` runs: that is OLED Care's pixel shift, not the screen saver (that one is "ASUS OLED Care ScreenSaver", installed as a Windows screen saver and now not selected). It never took the input desktop all session |
| another session in `C:\dev\kudu` | **none**: one Claude Code session (this one) and Remote Control |
| Windows 11 Notepad's `TabState` | **45 files**: it would reopen the owner's tabs, so I3's stand-in stays (decision 7) |

## The tests

`scripts\e2e-windows.ps1 -IdleS 180` (the 3-minute rule); every UI test checked the screen saver
and the idle time first, and stopped on any input that wasn't its own.

| # | test | result | notes |
|---|---|---|---|
| 1 | app switches within 2 s | **pass** (3 runs) | Notepad stand-in, Explorer, Word, Edge, twice: **0–11 ms** from each window coming forward to its app event in the probe. The first run passed without Explorer: the test looked for the folder's name, and Windows 11 titles it `<folder> - File Explorer`. It found no window, left Explorer out and left it open (I closed it, as the test's own). Fixed; now required |
| 2 | document state through the focus | **pass**, after two test fixes | Notepad stand-in (real keys), Word, Excel, PowerPoint: new → untitled; typed → edited; saved → the path, not edited; typed again → edited. Every state landed through the hooks, the daemon's reads and the store. Failure 1: a new window comes forward by itself, so its first event arrived *before* the test's `activate`, and the test only looked after it. Failure 2: the stored path's scratch folder `kudu-e2e-docs-<pid>-<ms>` was redacted to `[number]` (9+ digits: by design), and the test expected the raw path |
| 2b | Office signals without the focus | **pass** (3 runs) | 12 reads through `OfficeReader`, no timeout |
| 3 | excluded app | **pass** | the test app as `KeePassXC.exe` with a planted caption: no event names it, the caption is in no byte, ≥ 5 s excluded, its window never read |
| 4 | browsers fail closed | **pass** | Edge and Chrome, fresh profiles, planted title and file name: time under each browser, "page hidden", the planted strings in no byte and not in the probe; 6 windows never read |
| 5 | redaction live | **pass**, after the same test fix as 2 | Word saved as `report jane.doe.e2e@example.com 4111 1111 1111 1111.docx` → stored `report [email] [number].docx`; neither string in any byte |
| 6 | lock and sleep, injected | **pass** | as in I3 |
| 7 | `taskkill /F` under the supervisor | **pass** | back in 1.36 s, 3.1 s lost (bound 6.5 s) |
| 7b | the real login item | **pass**, now also through a piped PowerShell | back in 1.34–1.55 s after `taskkill /F`; uninstall and wipe clean. On HEAD's code (before the fix) it **fails**: "install's output never closed" |
| 8 | pipe ACL, second daemon, pause | **pass** | `O:<user>D:P(A;;FA;;;<user>)(A;;FA;;;SY)` |
| 9 | budget, 60 min with the workload | **pass** | below |
| 10 | other apps not heavier, under load | **pass** | below |
| 11 | everything still passes | **pass** | `cargo test --workspace`: 161 pass, 0 fail, 12 ignored; clippy `-D warnings` clean; all 67 mutation patterns still apply to the code (56 run on Windows). The full mutation run (an hour) wasn't repeated: the only product change is `spawn_detached`, whose regression test is 7b, shown failing on the old code |

**Why every test after the first skipped in the first attempt (fixed before any run above
counted).** Each test is its own process, and Windows counts the keys a test sends as input. So
test 2 saw "the laptop was used 0 s ago" after test 1's keys. The guard only knew its own
process's input. Now the tests record their own input across processes (`ui::ledger`, a
two-number file in `%TEMP%`, removed when the run ends). Any input that isn't on record still
stops a test at once.

**One real input during the session**, at about 00:42:44 (one event, then nothing for 6
minutes): my rerun of 1, 2 and 5 skipped and waited it out. Nothing on the laptop sends input on
a timer; I sampled it for 5 minutes.

## Budget: 60 minutes with the workload

`scripts\budget-windows.ps1 -Minutes 60 -QuietMinutes 15 -IdleS 180`, 01:07–02:07: the release
build installed as a login item under a test label, on a scratch store with its key in
Credential Manager, sampled once a second from outside. The workload (`budget_workload`):
- a ring of four windows: the Notepad stand-in, a second test window, an Explorer window, and a
  fresh-profile Edge on a local page;
- one brought forward every 4–8 s (about 6 s on average) for 45 minutes, typing into the
  stand-in each time it came up;
- then 15 minutes with no input, the daemon going idle at its 5-minute timeout.

| | **I3b: workload hour** | I3: idle hour (behind the screen saver) | macOS (I2/R1, a 2015 Air) | internal target |
|---|---|---|---|---|
| **CPU, average** | **0.031% of one core** (0.002% of the machine) | 0.016% | 0.036–0.038% | < 0.5% |
| CPU per 5 s window | p50 0.000%, p95 0.260%, max 0.625% | p50 0.000%, p95 0.260%, max 0.625% | | |
| **memory** | **working set max 13.7 MB** (p50 13.4); private max 2.8 MB | 13.6 MB; private 2.7 MB | 9.1–9.2 MB RSS | < 30 MB |
| **context switches** | **5.5 a second** (p95 per 5 s: 8.8) | 3.3 (p95 4.4) | (wakeups, not comparable) | none (I3's decision 19) |
| writes | 2,136 SQLite pages (35.6 a minute); I/O 146 KB a minute | 1,322 (22.0 a minute); 89 KB a minute | | |
| what the daemon saw | 3,660 ticks, longest gap 1,016 ms, 0 late; **453 app switches, 943 window reads, 244 windows never read** (Edge); 907 events, 674 flushes; idle at the end | 3,661 ticks, 4 switches, 164 reads | | |
| the supervisor | 0.000% of one core, working set 7.4 MB, private 1.5 MB, 0 switches a second | 0.000%, 16.7 MB, 1.5 MB | | |

**Verdict: PASS**, against every internal target and the public promise.

- The workload doubled the CPU (0.016% → 0.031%), which is still 16× under target and at the
  Mac's level on a far slower CPU. It added about 2 context switches a second: each app switch
  wakes the hook thread and the watcher, and each title change the per-process hook.
- **Not in this workload: Office.** No Office app was in the ring, so the hour made 0 Office COM
  calls. Office's reads are timed in test 2 (no timeouts), but their share of an hour isn't
  measured. A ring with Word in it is the next budget's to add (Word must not be the owner's
  open instance).
- This laptop is fast: an older PC is still the worst case.

## Other apps, under load (test 10)

`scripts\other-apps-windows.ps1 -Minutes 5 -Workload -IdleS 180`, 02:08–02:19.
- The new `-Workload` runs the same workload through both phases, with **the measured Edge in its
  ring**: Edge comes to the front about every 24 s and the daemon sees it there.
- The script also closes its `edge://accessibility` tab after each read now, so Edge shows its
  page again.

| phase | Edge's tree (8 processes), % of one core | working set |
|---|---|---|
| no daemon (and none before: the control) | 0.07% over 319 s | 545 MB |
| the daemon running on a scratch store | 0.04% over 318 s | 575 MB |

- 106 switches, typed 27 times.
- `edge://accessibility` before any daemon and after the daemon ran: **native API support on
  both times, web accessibility off both times**, every other mode off. As in I3, the native
  mode was already on before any daemon ran (the control): something else on this laptop asks.
- The daemon never reads a browser's window. The 0.03-point difference is noise in the
  daemon's favour; the working set differs by what Edge rendered.

## Decisions I made

1. **Branch from `origin/win/i3`.** `main` (`3f98ae0`) doesn't contain I3's commits.
2. **The 3-minute rule is a flag, not a new default.** `-IdleS 180` on `e2e-windows.ps1`,
   `budget-windows.ps1` and `other-apps-windows.ps1` sets the product's `E2E_IDLE_S`. Ten minutes
   stays the default for anyone else's PC. `e2e-windows.ps1 -Only` takes several names
   (`e2e_2_document,e2e_5_`), so one run keeps its input ledger across tests.
3. **The tests' own input is remembered across processes** (`crates/e2e/src/windows.rs`,
   `ui::ledger`):
   - `send` records the last real input before its own keys, and its own last input;
   - the idle time is measured from the real one while Windows' last input is still the tests';
   - the scripts remove the file at the end.
4. **Test fixes, not product fixes, for 1, 2 and 5:**
   - Explorer's Windows 11 caption;
   - waiting for a window's first event from before it starts;
   - the expected stored path goes through the same `redact()` as the store.

   Redacting a 9-digit `<pid>-<ms>` folder name is the designed rule (a digit run of 9+ with
   separators). `WINDOWS_SIGNALS.md` now says paths are redacted like titles: a folder named
   like an id or a timestamp may be stored as `[number]`.
5. **The supervisor now inherits no handle** (`win::spawn_detached` → `CreateProcessW` with
   `bInheritHandles` false; it takes the program and arguments instead of a `Command`).
   - **Found when installing for real:** run from PowerShell with its output read through a pipe,
     `install` never returned. I reproduced it on the old binary with a scratch store.
   - **Cause:** I3 cleared inheritance on the CLI's own standard handles. But PowerShell passes
     its own (inheritable) output pipe to `kudu.exe` as an extra inherited handle, and Rust's
     `Command` always passes every inheritable handle on.
   - **Who it hits:** any script, scheduler or remote session that runs `install` and reads its
     output. That includes Remote Control, and the Run key's restart path uses the same function.
   - **Test:** 7b runs `install` through PowerShell with a piped reader and a 60 s limit (killing
     PowerShell on timeout, so the test fails rather than hangs). On HEAD's code: FAIL. Fixed:
     pass, twice.
6. **The workload can include a caller's window** (`WORKLOAD_HWNDS`), which test 10 needs. When
   it is given, the workload starts no Edge of its own and never closes the caller's window.
7. **Notepad stays the stand-in**: its `TabState` held 45 files (counted, none read).
8. **No CI workflow change this session**, so no patch.
9. **A real-day script** (`scripts\realday-windows.ps1`) instead of a list of commands. It
   prints:
   - the status, without the frontmost app;
   - a budget of the installed daemon, measured from outside;
   - the day's totals: hours, switches and counts.

   It never prints an app's, a document's or a domain's name: `metrics --json` has them
   (`per_app_ms`, `per_doc_ms`), so the script reads the JSON and prints only counts.
10. **Kudu Dev was installed, then reinstalled once the fix was in.** `install` stops the running
    daemon, copies and starts again; the owner's data stayed (34 → 37 events).

## What else happened

- **Two Windows Update restarts, at 02:51 and 02:54.** System event 1074: `MoUsoCoreWorker.exe`
  ("Service pack (Planned)"), then `TrustedInstaller.exe` ("Upgrade (Planned)"), both as SYSTEM.
  Nobody asked for them. They interrupted my check of the old code (the 7b run on the mutant),
  which left that test's login item, Credential Manager key, installed copy and scratch store. I
  removed all four with the test binary's own `uninstall` and `wipe`, and reran the check
  afterwards.
- **What the restarts proved:**
  - **The Run key at a real sign-in** (I3's untested path) works. The supervisor and daemon
    started at 03:31:22, at sign-in, and recorded at once.
  - **Shutdown:** the daemon's log has **no "stopping" line** for the restart. It was ended
    without the log-off notice reaching it, or before it could log. Up to one 5 s flush of
    events may be lost at a restart. The store opened and recorded normally afterwards. Worth a
    look in a later session: the `WM_ENDSESSION`/`CTRL_SHUTDOWN_EVENT` path. A message-only
    window gets no broadcasts.
- **Word and safe mode:** never offered.
  - Word started through COM 11 times this session and opened normally each time.
  - Office's alert log (`OAlerts`) has no safe-mode entry for the last two days.
  - COM starts skip that prompt, so it may still appear the first time the owner opens Word
    himself. If so, **No** is the answer.
- **Someone used the laptop from about 03:31** (after the restarts), while I finished. Nothing
  after that drove the UI: 7b, the install and the checks open no window and send no input.

## Kudu as I left it (03:40)

```
daemon: running (pid 22992, up 0h 03m 50s, kudu 0.1.0)
db: C:\Users\a_elk\AppData\Roaming\Kudu Dev\kudu.db
key store: Windows Credential Manager (target com.yourkudu.kudu.dev:default)
sqlcipher version: 4.14.0 community
host: ASUS-UX3405
recording: yes
idle: no
events: 37 stored, 0 waiting for the next flush
writes: 49 flushes, 99 rows, 98 pages; last flush 0.0 s ago
signals: 463 received; dropped while paused 0, while locked or asleep 0
watcher: 230 ticks (longest gap 1016 ms, 0 late), 1 app switches, 47 window reads (0 failed), 0 windows never read (browsers, excluded apps), 0 clock jumps
paused: no
retention days: unlimited
excluded apps: -
excluded domains: -
login item: "C:\Users\a_elk\AppData\Local\Programs\Kudu Dev\kudu.exe" daemon --supervise
```

(The `frontmost:` line is left out: it names the owner's app.)

- **Installed:** `%LOCALAPPDATA%\Programs\Kudu Dev\kudu.exe`, the release build of `328507d`
  (with the fix).
- **Login item:** `HKCU\...\Run\com.yourkudu.kudu.dev`.
- **Key:** Credential Manager, target `com.yourkudu.kudu.dev:default`.
- **Data:** `%APPDATA%\Kudu Dev\kudu.db`. **Log:** `%LOCALAPPDATA%\Kudu Dev\daemon.log`.
- **Supervisor check:** `taskkill /F` of the daemon → a new daemon answered **1.27 s** later.
  The same supervisor kept running, and the Run value was unchanged.

Removed: every test daemon, login item, key, installed copy and scratch folder (checked: only the
owner's Run value, key and installed copy remain); the input ledger; my logs in `%TEMP%`. Kept:
the repository's `target\` (the real-day script uses `target\release\kudu-budget.exe`).

## For you: the remote real-day check

After a day of his normal use, on the laptop (Remote Control or remote desktop), in PowerShell:

```powershell
cd C:\dev\kudu
git pull
powershell -ExecutionPolicy Bypass -File scripts\realday-windows.ps1 -Day 2026-10-16
```

- **`-Day`:** the day he used it. Leave it out to report on today.
- **What runs:** the installed daemon is sampled for 10 minutes (`-Minutes` to change), which is
  fine while he works.
- **What it prints:** the status (without the frontmost app), the budget block, and the day's
  totals: active, idle, locked, asleep, excluded and after-hours hours; switches; and how many
  focus blocks, apps, documents and domains. No names and no titles. All of it can go into
  `docs/dogfood.md` (which doesn't exist on any branch yet).
- **Watcher line:** the status's watcher line (ticks, longest gap, late ticks) answers the pulse
  and jitter question for Windows.
- **Lock and sleep:** his real ones show up as `locked` and `asleep` hours. Until now they were
  only injected.
- **Never share:** `kudu timeline`, `probe`, `export` or `metrics` without the script. They show
  his titles and file names.

**To uninstall and wipe, if ever needed:**

```powershell
$k = "$env:LOCALAPPDATA\Programs\Kudu Dev\kudu.exe"
& $k uninstall      # the login item, the daemon and the installed copy
& $k wipe --yes     # the database and its Credential Manager key
Remove-Item -Recurse -Force "$env:APPDATA\Kudu Dev", "$env:LOCALAPPDATA\Kudu Dev"   # the empty data folder and the log
```

## A reminder for you

**Turn the ASUS OLED Care screen saver back on**: in MyASUS's OLED Care settings, or in Windows'
screen saver settings ("ASUS OLED Care ScreenSaver"; it is set to None for this session). The pixel shift was on
throughout and needs nothing.

## Next

- **Budget:** add Word to the workload's ring (the Office share of an hour), and an 8-hour day
  on this laptop (in the plan for 20–26 Oct).
- **The shutdown path:** whether the daemon flushes at a restart, and a hidden top-level window
  for `WM_ENDSESSION` if not.
- **Notepad's own captions:** check them on a PC whose Notepad has no tabs to restore.
- **Merging `win/i3` and `win/i3b` on the Mac:** apply I3's CI patch, run the macOS tests and the
  mutation check there. `win/i3b` touches no macOS code: e2e's Windows files, the daemon's
  `win.rs`/`winlogin.rs`, scripts and docs.
