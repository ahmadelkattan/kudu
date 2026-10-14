# Session I3: Windows capture and the daemon

14 October 2026, on the reference Windows laptop (Windows 11 Home 26H2, build 26300, Intel Core
Ultra 9 285H, 16 logical CPUs, 31 GB, Microsoft 365 apps 16.0.20430), unattended, steered through
Remote Control. It belongs to someone else: everything below ran in `C:\dev\kudu`, its `target\`
and temp folders the session made and removed.

**Headline.** Kudu now records on Windows with the macOS design, not a copy of it.
- The watcher's state machine, idle, clock and document rules moved out of `capture-macos` into
  a shared crate (`crates/watcher`), which `crates/capture-windows` drives.
- It follows the foreground app through out-of-context window-event hooks (no DLL in any process,
  no input hook), reads captions with `GetWindowTextW` and Office's document through Office's own
  object model, and never touches a browser's or a password manager's window.
- The daemon is the same daemon: one store, a 5 s flush, the same JSON lines over a named pipe
  whose ACL holds only the user and SYSTEM, and the key in Credential Manager under the brand's
  target. A per-user login item runs a supervisor, which brought the daemon back 1.4–1.5 s after
  `taskkill /F`, with 3.8 s lost.
- **Budget, 60 minutes, the release build installed as a login item:** 0.016% of one core on
  average, a 13.6 MB working set (2.7 MB private), 3.3 context switches a second. That is inside
  the targets (0.5%, 30 MB) by 30× and 2×. This laptop is fast, and the hour was idle (below).
- **Tests:** 161 pass, 0 fail, 12 ignored (the live tests). The mutation check catches 56 of
  the 56 mutations that apply on Windows (14 new for I3). 11 more break Unix- or macOS-only code
  and are skipped here.

**What got in the way.** A vendor's OLED-care screen saver held the laptop's screen for the whole
session.
- While a screen saver has the input desktop, Windows lets no program bring a window forward or
  type: `SetForegroundWindow` fails and `SendInput` is refused. The session must not dismiss it:
  it is the owner's app, and waking the screen is a person's job.
- So the tests that drive the UI (1 to 5) skipped with that reason, and the budget hour had no
  app switching.
- Everything that doesn't need the focus ran live: lock and sleep injected, `taskkill /F` under
  the supervisor, the real login item, the pipe, Office's document signals (through COM, behind
  the screen saver), the budget, and the other-apps check.
- It also exposed a product bug, now fixed (decision 4). Something on this laptop held "display
  required" all session, and by the brief's rule that would have kept the user "active" forever.
- And **Windows 11 Notepad was never started**: its session folder held state, so it would have
  reopened the owner's tabs (decision 16).

## Part 0: CI and the build here

`gh run list` showed three runs:
- **R1's push (`38578848570`, 14 Oct 14:15)** failed on Windows only, at the Build step. These
  were the six E0283 errors in the CLI that R1's Part 0 commit `9accd20` fixes. Every other job
  passed.
- **The latest run (`38606918074`, "Docs: plan after R1")** passed every job but Windows, which
  was still `in_progress` when I looked and never finished. Actions minutes ran out. So no CI
  run has yet confirmed `9accd20` on a Windows runner, nor `8a35e5c`'s release budget build, nor
  the brand scans on a CRLF checkout.

Per your instruction, I verified all three here instead:
- **`9accd20`:** `cargo build --workspace` and `cargo test --workspace` pass on R1's tree (133
  passed, 1 ignored, before any I3 change).
- **`8a35e5c`:** `cargo build --release --locked -p kudu-budget -p kudu-cli` passes from Git
  Bash, with MSYS `perl` first on the `PATH` and `OPENSSL_SRC_PERL` set to Strawberry Perl. That
  is exactly the CI step's situation (7 min 49 s).
- **The brand scans** pass on this CRLF checkout (`core.autocrlf=true`).

One new failure, found here: Rust 1.99 reports linker output as a warning, and MSVC prints
LNK4099 for every object of the vendored OpenSSL (a PDB it doesn't ship). That would fail
`clippy -D warnings` on Windows. Silenced for MSVC only, in `.cargo/config.toml`.

## What was built

| piece | where | what it does |
|---|---|---|
| the shared design | `crates/watcher` | the state machine behind the `Os` trait, idle, clock jumps, document rules; moved from `capture-macos` (history kept), with the watcher names and the window rules as configuration. `capture-macos` re-exports it |
| the Windows watcher | `crates/capture-windows` | `doc.rs` (pure): the Windows rules per app. `power.rs` (pure): suspend + display state → asleep, and when a display request means a call. `win/`: a message-only window on its own thread; foreground and per-process title hooks; captions; app ids and names (`FileDescription`, store apps behind `ApplicationFrameHost`); `GetLastInputInfo`; `SystemExecutionState`; screen savers; WTS lock and log off; suspend/resume and display callbacks; a coalescable 1 s timer; Office's document on its own COM thread with a timeout |
| the daemon on Windows | `crates/daemon` (`server_windows.rs`, `client_windows.rs`, `run_windows.rs`, `win.rs`, `winlogin.rs`) | the named pipe (ACL, first instance, client SID check; the client refuses a pipe another user serves), `LockFileEx`, the daemon loop (Ctrl-C, console close, log off, `shutdown` request), the supervisor, the Run-key login item, SIDs, quoting |
| the key | `crates/core/src/key.rs` | Credential Manager, target `ACTIVE.credential_target(account)`, persisted on this machine only |
| the CLI | `crates/cli` | `daemon --supervise`, `install`, `uninstall` on Windows; every data command through the pipe while the daemon runs; `status` shows the pipe and the login item |
| privacy | `crates/core/src/privacy/defaults.rs` | password managers and Windows' credential prompt by exe name, with a test |
| budget | `crates/budget/src/attach.rs` (subagent) | `kudu-budget --pid` on Windows: CPU, working set, private bytes, context switches (`NtQuerySystemInformation`), I/O writes, SQLite pages over the pipe |
| tests | `crates/e2e` (`src/windows.rs`, `src/bin/test-window.rs`, `tests/windows.rs`), `crates/daemon/tests/ipc.rs` | 11 ignored live tests, the input guard, a test app that can stand in for any exe; the IPC tests now run on Windows too |
| scripts | `scripts/` | `e2e-windows.ps1`, `budget-windows.ps1`, `other-apps-windows.ps1`, `install-windows.ps1`; the mutation check is OS-aware and byte-exact |
| CI | `.github/workflows/ci.yml` | your rules (decision 21), clippy on Windows, the zipped dev build |
| docs | `docs/WINDOWS_SIGNALS.md` (new), README's Windows section, `EVENTS.md`, `BRAND.md` | |

## What is proven

"Caught" means `scripts/mutation-check.py` broke that part on purpose and the named tests
failed. **Final run on this laptop: 56/56 caught, 11 skipped** (they break `flock`, the Unix
socket's modes, launchd and the migration, which only the Mac compiles or tests; they were caught
there in R1). I1's, I2's and R1's other mutations are all still caught, here. The 14 new ones:
the pipe letting any user in, the pipe without its own ACL, a second server taking the pipe's
name, the Windows lock broken, the supervisor waiting two minutes, the key's target not the
brand's, a Windows password manager not excluded, Windows writing macOS's buckets, Office's
`Saved` ignored, Notepad's `*` ignored, untitled ignoring the saved path, a OneDrive URL kept as a
path, the display going off not counting as sleep, a display request behind a screen saver
keeping the user active.

One of them taught something. With the Windows lock broken, a second daemon was *still* refused,
by the pipe (only the first server may create it), so the test passed for the wrong reason. It
now requires the lock's own refusal, and the pipe's guard has its own test and mutation.

| # | the brief's test | test | result on this laptop | how we know it can fail |
|---|---|---|---|---|
| 1 | **App switches** land with the right exe within 2 s | `e2e_1_app_switches_land_within_two_seconds` (a Notepad stand-in, Explorer, Word, Edge, twice) | **skipped: the screen saver.** The test is written and compiles; it activates each window and waits for the probe's app event | it asserts each lands within 2 s; the watcher's activation path is unit-tested on a fake OS (`watcher::core`) |
| 2 | **Document state** in Notepad, Word, Excel | `e2e_2_document_state` (the focus path) and `e2e_2b_office_signals_without_focus` | **2b passes, twice**: Word, Excel and PowerPoint each new → untitled; typed → edited; saved to a temp path → that path, not edited; typed → edited; closed without saving. 12 reads through the real `OfficeReader`, no timeout. **2 skipped: the screen saver.** Notepad itself never started (decision 16) | caught: Office's `Saved` ignored; untitled ignoring the path; a OneDrive URL kept; Notepad's star ignored |
| 3 | **Excluded app** with a planted title | `e2e_3_excluded_app` (the test app as `KeePassXC.exe`) | **skipped: the screen saver** (it must be the foreground app). The first attempt, before I found the screen saver, failed at activation, which is how I found it | caught: a Windows password manager not excluded; I1's "excluded apps recorded"; I2's "reads excluded windows" (in the shared core) |
| 4 | **Browsers fail closed** | `e2e_4_browsers_fail_closed` (Edge and Chrome, fresh profiles, a planted title and file name) | **skipped: the screen saver.** The core's rule and the watcher's skip are unit-tested and caught as in I2 | caught: "browser windows keep their page" (I2), "reads browser windows" |
| 5 | **Redaction live** | `e2e_5_redaction_live` (Word saving under an email and a card number) | **skipped: the screen saver** | caught: "no redaction" (I1) |
| 6 | **Lock and sleep, injected** | `e2e_6_nothing_recorded_while_locked_or_asleep` | **pass** (no UI, on the idle heartbeats): `WTS_SESSION_LOCK`/`UNLOCK` and `PBT_APMSUSPEND`/`PBT_APMRESUMEAUTOMATIC` posted to the daemon's own window; a `locked` and an `asleep` interval each span the injected one; nothing else covers any instant inside; recording resumed after each | caught: "sends while locked", "lock state at start ignored" (the shared core's tests); "the display going off isn't sleep" (`power.rs`'s tests) |
| 7 | **Crash and restart** | `e2e_7_taskkill_under_the_supervisor`, `e2e_7b_install_and_uninstall_the_login_item` | **pass**: under the supervisor, `taskkill /F` → a new daemon answered **1.51 s** later; `quick_check` and `cipher_integrity_check` pass; **3.8 s lost** (bound 6.5 s). 7b, the real login item (Run value, installed copy, a Credential Manager key under a test account): back **1.41 s** after `taskkill /F`; `uninstall` removed the value, the daemon and the copy; `wipe` the store and the key | caught: "supervisor waits two minutes"; "no 5 s flush" (I2) |
| 8 | **IPC** | `e2e_8_pipe_acl_second_daemon_and_pause`, `daemon/tests/ipc.rs` (now on Windows too), `win::tests` | **pass**: the pipe's security, read from the pipe: `O:<user>D:P(A;;FA;;;<user>)(A;;FA;;;SY)`. A second daemon on the store exits 3 (the lock); a second server can't create the pipe; a pause through the pipe (`kudu pause`) records nothing until `kudu resume`. **Another SID is refused**: unit test on the rule (this PC has no second user) | caught: "any user may connect", "the default ACL", "a second server", "the Windows lock broken" |
| 9 | **Budget, 60 minutes** | `scripts\budget-windows.ps1` | **pass**: 0.016% of one core, 13.6 MB working set, 3.3 context switches/s. An idle hour (below) | the harness exits non-zero on a missed target |
| 10 | **Other apps not heavier** | `scripts\other-apps-windows.ps1` | **pass, within what this run can show**: Edge (a fresh profile, its whole process tree) 0.10% of one core over 5 min with no daemon, 0.00% with one; Edge's "web accessibility" mode off before and after; its "native accessibility API support" was **already on before any daemon ran** (the control), so not Kudu's doing. Edge sat behind the screen saver (occluded, throttled), and the daemon never sees an app that isn't in front, so the CPU comparison can't show much. No Electron app: none of the test's own is installed, and I didn't look through the owner's | the control reading: a daemon that switched Edge's mode on would show "web" on after |
| 11 | **Everything from I1, I2, R1 still passes on Windows** | `cargo test --workspace`, the brand scans, the mutation check | **pass**: 161 tests (133 before I3), the brand scans with the new PowerShell scripts tracked, 56/56 mutations | — |

### Also proven

- **Office's reader under the daemon's rules** (2b): what COM says comes through
  `OfficeReader`'s own thread and timeout, and `doc::window_obs` turns it into the stored flags.
- **The screen saver read**: with the OLED-care saver up, `SPI_GETSCREENSAVERRUNNING` and the
  input desktop's name (`Screen-saver`) both say so; the daemon then went idle at the last input
  instead of staying "active" on the display request.
- **The lock state read** (`WTSSessionInfoEx`) reads this unlocked session as unlocked, so its
  flag order is the documented one here.
- **The Windows names reach the shared core** (`capture-windows` `tests`): `win-*` buckets,
  Notepad's star read by the Windows rules; the lock reconciliation off only with
  `--test-notifications`.
- **The supervisor's back-off** (`run::tests`): after a run of a minute or more, 250 ms; quick
  deaths 1 s doubling to 60 s.
- **Pipe names** (`win::tests`): the default store's is `ACTIVE.windows_pipe(<SID>)`, any other
  store's is distinct per path (case-insensitive).
- **`kudu probe`, `pause`, `resume`, `status`** over the pipe, by hand on a scratch store (idle
  events streamed; the status names the login item).
- **The key's target is the brand's** (`key::tests`), and the real Credential Manager round trip
  ran three times (7b, the budget, by hand): created, read by the daemon with no dialog, deleted
  by `wipe`.

## What is assumed and not yet proven

- **The focus path, live**: app switches, titles from real apps, the per-process title hook,
  Office through the foreground, Edge's and Chrome's windows never read, the excluded app, the
  redaction through a real window. All written as tests 1–5, all skipped here for the screen saver.
  The pieces are tested on a fake OS and by 2b; the wiring between the hooks and the core is not
  yet seen on this laptop.
- **Windows 11 Notepad's own captions** (`*Untitled - Notepad`, the localised "Untitled"): unit
  rules from its documented behaviour, never seen (decision 16).
- **Real lock, real sleep, Modern Standby**: only injected. The real WTS and power callbacks are
  registered (the display callback reported "on" at registration), but nobody may lock or sleep
  this laptop.
- **The Run key at sign-in**: `kudu install` writes it and starts the supervisor itself; a real
  sign-in never happened. Started from the Run key the supervisor should find a console window
  of its own and restart itself without one (a flash at sign-in); that path is untested.
- **Context switches as the wakeup proxy**: they count every time any of the daemon's threads
  was switched in, not only timer wakeups. Cross-checked against Windows' own counter
  (`\Thread(kudu/*)\Context Switches/sec`, summed over the daemon's 9 threads): 3.4–4.0 a second
  at rest, against the harness's 3.3–3.6 for the same kind of run. How many of them woke an idle
  core (macOS's "package idle" wakeups) Windows doesn't say without admin rights.
- **Budget under real use**: the hour was idle behind the screen saver (no app switches, no
  window reads but a few, no Office calls), and the mutation check and the Office test ran during
  it. Foreground changes, title reads and Office COM calls add work the hour didn't have. A
  busy hour (scripts\budget-windows.ps1 with the screen awake) is on the checklist.
- **macOS and Linux still build**: I can't build either here, and CI doesn't run for `win/*`.
  The macOS code was touched in five places: `capture-macos/src/lib.rs` re-exports the moved
  modules; its `Cargo.toml` depends on `kudu-watcher` instead of `serde` (nothing left in it used
  serde); `macos/ax.rs` gained `..Default::default()` in one struct literal; the macOS e2e helpers
  moved from `e2e/src/lib.rs` to `e2e/src/macos.rs` unchanged (`lib.rs` picks the OS's file); and
  the budget subagent added two `None` fields to the macOS sample. On Unix, the
  CLI's changes remove `cfg(unix)` gates around code that already compiled there, the daemon's
  Unix files are unchanged but for the shared `proto.rs`/`service.rs` (`Shutdown`, `socket`),
  and `ipc.rs` keeps its Unix checks behind `cfg(unix)`. Run `cargo test --workspace`, clippy
  and `scripts/mutation-check.py` on the Mac (or `main`'s CI)
  after merging.
- **CI's new workflow and the Windows dev artifact**: never run (no minutes, and `win/*` skips
  CI). The matrix expression and the artifact step need a run on `main` or by hand.
- **Smart App Control**: off here. With it on, Windows refuses unsigned binaries outright, with
  no click-through: a real user couldn't run this dev build at all, and `kudu install` would fail
  at its first step. Signing comes with the alpha.

## Decisions I made

1. **The shared design is a crate, `crates/watcher` (`kudu-watcher`)**: `core.rs`, `afk.rs`,
   `clock.rs` and `doc.rs` moved there with `git mv` (history kept), unchanged except for two
   seams: the bucket watcher names (`WatcherNames::MAC`, `::WINDOWS`: `win-app`, `win-window`,
   `win-afk`, `win-system`) and the window rules (`Config::describe_window`, macOS's
   `doc::window_obs` by default) are now configuration. `capture-macos` re-exports the four
   modules, so every macOS path (`kudu_capture_macos::core::Config`, …) still works and the macOS
   layer needed one edit (a `..Default::default()` for two new snapshot fields).
   `assertions.rs` stayed: it is macOS's.
2. **Windows' window rules are their own** (`capture-windows/src/doc.rs`) over the same
   snapshot. Office's truth comes from COM: `Saved` (edited), `Path` empty (untitled, in any
   language), `FullName` (the path). Everything else is the caption: `*` (Notepad, Notepad++),
   `●` (VS Code and its forks), the app's name for a new document. A document must be a local
   file: an `https:` OneDrive/SharePoint `FullName` is not kept, as on macOS.
3. **Office's object model through the window, not the running-object table.** The object comes
   from the focused window's document pane (`AccessibleObjectFromWindow(OBJID_NATIVEOM)`), so two
   Office instances can't answer for each other, and Office needn't have registered itself yet.
   That call returns Office's native object model; it asks for no accessibility tree. Calls run
   on their own COM thread: a 0.5 s timeout, nothing queued behind an unanswered call, a 10 s
   back-off after a timeout or error, cleared when Office is activated again.
4. **A display request counts as a call or a video only while no screen saver has the screen.**
   Windows says whether *some* process holds `ES_DISPLAY_REQUIRED`, not which (that needs admin).
   On this laptop something held it all session, so by the brief's rule the user would never have
   gone idle. Behind a screen saver nobody watches a call, so it no longer counts there. A
   keep-awake tool holding the display on while the screen is awake still keeps the user active
   past 5 minutes: documented in `WINDOWS_SIGNALS.md` as the known limit.
5. **Sleep = suspended or display off** (`power.rs`). Modern Standby may send no suspend message,
   and freezes desktop apps after the display goes off. A resume, or input after the display went
   off, ends it, so a missed "display on" can't stop recording for good. Both power sources are
   callbacks (`RegisterSuspendResumeNotification`, `PowerSettingRegisterNotification` with
   `DEVICE_NOTIFY_CALLBACK`) that post to the watcher's window: a message-only window receives no
   broadcasts.
6. **The title hook is per process.** `EVENT_OBJECT_NAMECHANGE` fires for every element of every
   app; hooked globally it would wake the daemon for every clock tick and progress bar on the
   desktop. It is set for the foreground app's process only (never a browser's or an excluded
   app's), and only the foreground window's own caption counts. The foreground hook is global,
   with `WINEVENT_SKIPOWNPROCESS`.
7. **KeepAlive on Windows is a supervisor**, `kudu daemon --supervise`, started by a value under
   `HKCU\…\Run`: it runs the daemon as a child with no window, its stderr in
   `%LOCALAPPDATA%\Kudu Dev\daemon.log` (rotated at 1 MB), and starts it again after any exit but
   a clean one (0) or "another daemon owns the store" (3): at once after a run of a minute or
   more, else after 1 s doubling to at most 60 s. A per-user scheduled task was the alternative;
   its restart-on-failure waits at least a minute, and a logon trigger may want admin rights. The
   supervisor costs one sleeping process (measured below). Killing the supervisor itself leaves
   the daemon running until the next sign-in.
8. **The login item runs an installed copy**, `%LOCALAPPDATA%\Programs\Kudu Dev\kudu.exe`: a
   running `.exe` can't be replaced, so a login item pointing into `target\` would break the next
   build. `install` stops a running daemon of that store first (a `shutdown` request), copies,
   writes the value and starts the supervisor; `uninstall` removes the value, stops the daemon
   and removes the copy and its empty folders. Started from the Run key the supervisor gets a
   console window; it restarts itself detached at once, so the window only flashes at sign-in.
9. **Stopping on Windows is a `shutdown` request on the pipe** (there is no SIGTERM). The pipe
   server answers it itself and stops the daemon, which flushes and exits 0, so the supervisor
   ends too. Ctrl-C, closing the console and `WTS_SESSION_LOGOFF` stop it the same way. On Unix the
   request is refused (signals stop the daemon there).
10. **The pipe**: `ACTIVE.windows_pipe(<user SID>)` for the default store; another store
    (`--db`, the tests) adds a 16-hex-digit hash of its path, so each store has its own daemon and
    pipe, as each has its own socket on macOS. DACL `D:P(A;;GA;;;<user>)(A;;GA;;;SY)`,
    `FILE_FLAG_FIRST_PIPE_INSTANCE` (a squatter or a second server can't take the name),
    `PIPE_REJECT_REMOTE_CLIENTS`, and the client's user SID checked on every connection
    (`GetNamedPipeClientProcessId` → its token; a token that can't be read is refused). The CLI
    opens the pipe at the identification level and refuses a pipe served by another user.
11. **One daemon per store is the same lock file**, taken with `LockFileEx` (Rust's
    `File::try_lock`), not a named mutex: the CLI already takes the lock to open a store directly.
12. **The key**: Credential Manager, a generic credential with the explicit target
    `ACTIVE.credential_target(account)`, persisted `Local` (this machine only): a roaming profile
    must never carry the key to another computer. `describe()` names the target.
13. **The daemon's log** is in `%LOCALAPPDATA%` (machine-local), the data in `%APPDATA%` (the
    brand's folder, decided before).
14. **Lock state at start**: `WTSQuerySessionInformation(WTSSessionInfoEx)`, whose flags are
    reversed only on Windows 7 / Server 2008 R2; checked live here (unlocked read as unlocked).
    Fast user switching and RDP disconnects count as locked.
15. **Tests inject lock and sleep by posting the real messages to the daemon's own window**
    (`WM_WTSSESSION_CHANGE`, `WM_POWERBROADCAST`), found by its class (a brand name) and pid. No
    other app sees them. With `--test-notifications` the 30-tick reconciliation with the session
    is off, as on macOS.
16. **Windows 11 Notepad is never started on this laptop.** It restores its previous session's
    tabs at launch: its session folder held state (I counted files, read none), so starting it
    would have opened the owner's documents. A stand-in (the `test-window` app copied as
    `notepad.exe`, with Notepad's captions, typed into for real) proves the watcher's path; Notepad
    itself is on the owner's checklist.
17. **The UI tests skip, not fail, when the UI can't be driven**: fewer than 10 minutes without
    input, or a screen saver on the input desktop. The lock, crash and IPC tests run either way
    (on the idle heartbeats when there's no UI). Office's signals got a test that needs no focus
    (2b): the window exists behind the saver and COM needs no focus.
18. **The excluded list gained Windows names**: `protonpass.exe`, Password Safe, KeeWeb,
    Buttercup, Sticky Password, Password Boss, Yubico Authenticator, and Windows' own credential
    prompt (`credentialuibroker.exe`) and `credwiz.exe`. `authenticator.exe` is broad (Yubico's
    name); excluding a stranger app by mistake fails closed.
19. **Context switches are the wakeup proxy** in the budget harness: the sum of
    `ContextSwitches` over the daemon's threads from `NtQuerySystemInformation(SystemProcessInformation)`
    (no admin). They are reported, not judged against macOS's 2/s wakeup target: every tick wakes
    two threads (the watcher and the recorder), so the floor is about 2/s by design.
20. **LNK4099 is silenced for MSVC** (`.cargo/config.toml`): the vendored OpenSSL's static library
    names a PDB it doesn't ship, and Rust 1.99 reports linker output as a warning that `-D
    warnings` turns into an error.
21. **CI (your instruction mid-session)**: no CI for `win/*` branches (push filter and a job-level
    check for pull requests from them); the macOS jobs only on a push to `main` or a manual run
    (the matrix is chosen by an expression); `Swatinem/rust-cache` kept and set to save on failure;
    clippy added to the Windows job (the lint job runs on Linux, which never compiles the Windows
    code); the Windows job zips `kudu.exe` with `scripts\install-windows.ps1` and uploads it. Since
    CI won't run for this branch, I ran fmt, clippy (`-D warnings`), the tests, `cargo deny check`
    and the mutation check here (cargo-deny installed per-user with `cargo install`; clippy and
    rustfmt added with `rustup component add`).

    **The workflow change is not on the branch: it is
    `docs/sessions/session_I3_ci_workflow.patch`.** The laptop's token has no `workflow` scope,
    so GitHub refused the push of any commit touching `.github/workflows/ci.yml`. Rewriting the
    branch's history was not allowed here, so I pushed the same four commits replayed from `main`
    without that file (same messages), and kept the change as a patch. To apply it on the Mac:
    `git apply docs/sessions/session_I3_ci_workflow.patch`, then commit and push from there. Until
    then the README's CI paragraph describes the workflow as it will be, and CI runs as before
    (including on `win/i3`, if it has minutes).
22. **The mutation check knows its OS**: each mutation may name the one OS whose code it breaks,
    and elsewhere it is SKIP, not counted. Files are read and restored byte for byte, so CRLF
    checkouts survive (Python's default code page here is cp1252, which also needed `utf-8`
    explicitly).
23. **The brand scan accepts `target\<profile>\kudu`** in PowerShell scripts, as the R1 report
    said it would, and nothing else: the scripts read every name from `kudu brand --json` and set
    the product's env vars through `ENV_PREFIX`.
24. **`kudu status` shows the pipe** (`socket` in its JSON) and, on Windows, the login item.
25. **Subagent**: one, for the budget harness's Windows attach mode (disjoint: `crates/budget`),
    briefed in full. I read its diff and checked its one doubt (that the windows crate's
    `Reserved3` in `SYSTEM_THREAD_INFORMATION` is `ContextSwitches`) against the documented x64
    layout. I wrote the watcher, the daemon, the privacy changes, the tests, the scripts and the
    docs.
26. **Two Word instances this session started were ended with `Stop-Process`.** My first
    PowerShell wrapper for COM assigned each line's *text* to its variable, so the Office test's
    setup failed after Word had started and left it running, and a manual probe left another
    (Word's interop wants `[ref]` for `Quit`). Both had `/Automation -Embedding` on their command
    line (started through COM) and appeared minutes earlier, while nobody used the laptop: they
    were this session's. Neither had a document open. The wrapper now dot-sources each line, stops
    on any error, and the Office helper quits (and, failing that, ends) the instance as soon as it
    owns one. Ending Word that way may make it offer safe mode once (on the checklist). PowerPoint
    still lingers after `Quit` and is ended the same way.


## Budget numbers (this laptop)

**This laptop is fast** (a 16-thread Core Ultra 9 285H): these numbers flatter Kudu. The worst
case on Windows still needs an older PC or a CPU-limited VM.

### The daemon, 60 minutes, as installed

The release build (thin LTO), installed by `kudu install --label <bundle id>.budget` on a scratch
store with its key in Credential Manager, run by its supervisor with no window, measured from
outside by `kudu-budget --pid` once a second from 21:59:55 to 22:59:55.

| | measured | internal target | public promise |
|---|---|---|---|
| **CPU, average** | **0.016% of one core** (0.001% of the machine) | < 0.5% | < 1% |
| CPU per 5 s window | p50 0.000%, p95 0.260%, max 0.625% | | |
| **memory** | **working set max 13.6 MB** (p50 13.4); private bytes max 2.7 MB | < 30 MB | < 100 MB |
| **context switches** | **3.3 a second** (p95 per 5 s: 4.4) | (no target; decision 19) | |
| writes | 1,322 SQLite pages (22.0 a minute); I/O writes 89 KB a minute | | |
| the supervisor | 0.000% of one core, working set 16.7 MB (mostly shared system DLLs), private 1.5 MB, 0 context switches a second over 60 s | | |

**Verdict: PASS**, against every internal target and the public promise.

**What the hour was.** The screen saver had the screen throughout, so the workload test (an app
switch about every 6 s, typing into the Notepad stand-in, a fresh-profile Edge on a page) could
drive nothing, and said so. The daemon recorded an idle hour: 3,661 ticks, the longest gap
1,032 ms, none late (the coalescable timer's 0.5 s tolerance never stretched a tick past the
pulse); 674 flushes; idle throughout. It saw 4 activations and made 164 window reads (the
Office test ran during the quiet phase and its windows came forward behind the saver), and no
Office calls. Also running during the hour: the full mutation check (an hour of `cargo test`) and
two runs of the Office test.

**Against macOS.** The Mac (I2/R1, a 2015 Air) ran at 0.036–0.038% and 9.1–9.2 MB RSS. Windows'
working set counts the shared system DLLs mapped into the process; the daemon's own memory
(private bytes) is 2.7 MB. The CPU is lower partly because the hour was idle and partly because
this CPU is several times faster.

### Other apps

`powershell -ExecutionPolicy Bypass -File scripts\other-apps-windows.ps1 -Minutes 5`, 23:2x, on
the release build. Edge on a local page with a fresh profile in a scratch folder; CPU is its whole
tree (9 processes: the browser, renderers, GPU, utilities), found by that folder on their
command lines, sampled every 5 s.

| phase | Edge's tree, % of one core | its working set |
|---|---|---|
| no daemon (and none before: the control) | 0.10% over 324 s | 628 MB |
| the daemon running on a scratch store | 0.00% over 324 s | 627 MB |

`edge://accessibility`, read through Edge's DevTools port (127.0.0.1, this profile only), before
the daemon started and after it ran: **native API support on both times, web accessibility off
both times**, every other mode off. The first version of the script started the daemon first
and could only show "on" at the end; the control (no daemon ever, then read) shows it was on
before, set by something else on this laptop (Edge enables it when any process asks a native
accessibility question of its windows; several Windows features and vendor tools do). What
would cost Edge memory and CPU is "web accessibility", the page trees: off.

Why the CPU says little: the screen saver had the screen, so Edge was occluded and throttled
(0.1% either way), and the daemon never sees or reads an app that isn't in front; with the screen
awake, Edge in front and the daemon watching it, the comparison means more (checklist). By
design the daemon never reads a browser's window at all.

## Dependencies and licences

New third-party crates: **none**. `windows` 0.62.2 (MIT OR Apache-2.0) was already in the lock
file (through the key store); `kudu-capture-windows`, `kudu-daemon`, `kudu-e2e` and `kudu-budget`
now use it directly with the features they need. New workspace crates: `kudu-watcher`,
`kudu-capture-windows` (UNLICENSED, ours). `cargo deny check`: advisories ok, bans ok, licenses
ok, sources ok.

## Cleanup (checked at the end)

Nothing of Kudu was installed on this laptop when the session began, and nothing is now. Checked
at the end (after the last test and the last mutation run):

| what | how it was removed | checked |
|---|---|---|
| the daemons | every test daemon stopped by its test (a `shutdown` request, or killed on a failure); the budget's and 7b's by `kudu uninstall` | no `kudu.exe` or `kudu-budget.exe` running |
| the login items | 7b's (`….e2e`) and the budget's (`….budget`) values under `HKCU\…\Run`, by `kudu uninstall`; the stuck first 7b run's by hand, with the same command | no value starting with the bundle id under the Run key |
| the installed copies | `%LOCALAPPDATA%\Programs\Kudu Dev\<label>\kudu.exe`, by `kudu uninstall`; the empty parent folder by hand after the first 7b run, by `uninstall` itself since | `%LOCALAPPDATA%\Programs\Kudu Dev` absent |
| the Credential Manager entries | the three test accounts' keys (7b twice, the budget), by `kudu wipe --yes` | `cmdkey /list` lists no target starting with the bundle id |
| the data and log folders | every store was a scratch store in `%TEMP%`; the default `%APPDATA%\Kudu Dev` and `%LOCALAPPDATA%\Kudu Dev` were never created | both absent |
| temp folders | each test's scratch folder removed by the test; one (the first test 3 run, which failed at activation) was left with its files held a moment too long, and removed by hand | no `%TEMP%\kudu-*` folder |
| test apps and browsers | closed by their tests (the test windows, the fresh-profile Edge and Chrome trees) | no test window or fresh-profile browser running |
| Office | the test's Word, Excel and PowerPoint instances closed their documents without saving and quit (PowerPoint ended after 15 s); two Word instances left by my first wrapper ended (decision 26) | no Word, Excel or PowerPoint running |
| Notepad | never started | nothing to remove |

Kept on purpose: the repository's `target\` (build outputs), and the per-user tools the session
installed (`cargo-deny` in `~\.cargo\bin`, the `clippy` and `rustfmt` toolchain components).

## A real-day checklist for the laptop's owner, only if he agrees

Everything below is optional, and only with his consent: Kudu Dev records his real activity
into a store on his laptop, encrypted, that never leaves it. He shares only the status, the
budget and the metric *totals*, never the timeline.

**Before:** Smart App Control stays off (it already is), and the OLED-care screen saver can stay
as it is.

1. **Install** (PowerShell, in `C:\dev\kudu`):
   ```powershell
   git pull
   powershell -ExecutionPolicy Bypass -File scripts\install-windows.ps1
   ```
   It builds the release binary, copies it to `%LOCALAPPDATA%\Programs\Kudu Dev\`, creates the key
   in Credential Manager (no dialog), adds the login item and starts the daemon. It ends with
   `recording: yes`. Then set a short name for the rest:
   ```powershell
   $k = "$env:LOCALAPPDATA\Programs\Kudu Dev\kudu.exe"
   ```
2. **Work a normal day.** Nothing to do.
3. **Lock once** (Windows+L, wait a minute, sign back in) and **sleep once** (Start → Power →
   Sleep, or close the lid, wait a minute, wake). This is the real lock and the real Modern
   Standby path that this session could only inject.
4. **At the end of the day**, in PowerShell (the status gives the daemon's pid and pipe):
   ```powershell
   & $k status
   $st = & $k status --json | ConvertFrom-Json
   .\target\release\kudu-budget.exe --pid $st.pid --duration 600 --socket $st.socket --label "end of day, 10 min"
   & $k metrics --day today
   ```
   Send `status`, the budget block and the metrics' **totals** (active time, idle, locked,
   asleep, switches). Not `kudu timeline`, not `kudu probe`, not `export`: those show window
   titles. In `status`, the watcher line (ticks, longest gap, late ticks) answers the pulse and
   jitter question for Windows.
5. **Optional, with the screen awake and the PC left alone for 10 minutes**, the UI tests this
   session couldn't run: `powershell -ExecutionPolicy Bypass -File scripts\e2e-windows.ps1`. They
   open and close their own windows only, and stop if he touches the PC. Send the results table.
6. **To uninstall and wipe:**
   ```powershell
   & $k uninstall        # the login item, the daemon, the installed copy
   & $k wipe --yes       # the database and its Credential Manager key
   ```
   Then `%APPDATA%\Kudu Dev` and `%LOCALAPPDATA%\Kudu Dev` (the log) can be deleted; neither
   holds anything else.

If Word asks to start in safe mode the next time he opens it, the answer is No: this session
ended two Word instances it had started through COM (decision 26).

## What I4 (the extension, Mac and Windows) should start with

1. **Pages land only through the `browser` bucket**, as I2 said: the extension's tab heartbeats
   (`BucketRef::browser(watcher, host, browser_app_id)`), with the core's domain rules and
   redaction. On Windows the browser app ids are exe names (`msedge.exe`, `chrome.exe`), already
   on the list; the watcher never reads a browser's window on either OS.
2. **The native-messaging host on Windows** is registered per user under
   `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\<host>` and
   `HKCU\Software\Google\Chrome\NativeMessagingHosts\<host>` (no admin), the host name from
   `ACTIVE.native_messaging_host()`. It should talk to the daemon over the pipe with a new
   `Request` variant, as a client like the CLI (`kudu_daemon::client`: it opens the pipe at the
   identification level and checks the server's user). The pipe's ACL already admits the user's
   own processes, which the host is. Never write the store directly.
3. **The extension's host process is started by the browser**: on Windows the browser runs it
   with a console (`chrome` uses `CREATE_NO_WINDOW`); keep it out of the daemon's process and
   short-lived.
4. **Test on Windows with fresh profiles** (`--user-data-dir` in a temp folder, as test 4 does)
   and `--load-extension`; and wake the screen first: the browser test needs the focus.
5. **Re-run this session's skipped tests first** with the screen awake (`scripts\e2e-windows.ps1`):
   1–5 are the focus path, which I4's browser time also relies on.

## Out of scope, noted, not started

- The extension (I4), contexts and AI (I5), any UI beyond the CLI, MCP, licensing, code signing,
  a real installer.
- Tempted, not started: reading the system's word for "Untitled" from Notepad's resources (as
  macOS reads AppKit's), a status line for "a keep-awake request is held" (it can't say whose
  without admin), and VS Code's caption checked live (a portable copy would have needed a 150 MB
  download into a temp folder).
