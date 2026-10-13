# solo — build session I2: Mac capture and the daemon

## Context
I'm building **solo** (a codename), a local agent that understands how a person works across every app on
their laptop. Two promises decide whether anyone installs it:
- **Safe:** nothing leaves the laptop by default.
- **Light:** the always-on part costs close to nothing in CPU, memory and battery.

**I1 is done** (`docs/sessions/session_I1_foundations.md`). It built the core: event model, encrypted store,
privacy rules, metrics, synthetic persona weeks with answer keys, and the budget harness.
- 88 tests pass, and 23 deliberate breakages are all caught.
- The core uses 0.052% of one core and 4.9 MB on this Mac.
- It captures nothing from the real OS.

**I2 makes it real on macOS.** It adds a daemon that watches the frontmost app, the focused window and its
document, idle, lock and sleep on this Mac. It records through I1's core, is installed as a login item, and
has a live probe, while keeping both promises.

## Running unattended
I won't be watching this session.
- **Don't stop to ask.** When a choice comes up, make the reasonable one, write it under "Decisions I made"
  in the report, and carry on.
- **Nothing may wait on a dialog.** Never trigger a permission prompt:
  - Check Accessibility with the no-prompt `AXIsProcessTrusted()`.
  - Check Automation with a harmless Apple Event to each app you script.

  If a permission is missing, build and unit-test everything, skip the live tests that need it, and list
  them for me.
- **This session drives the UI.** The planted end-to-end tests open apps, type, and close windows.
  - Run `caffeinate -dims` for the session's length so the screen doesn't sleep or lock.
  - Leave every app as you found it: close what you open without saving, and delete temp files.
- **Never lock the screen, sleep the Mac or log out.** Nobody is here to unlock it. Test lock and sleep with
  injected notifications or signals; the real ones go on my checklist.
- **Stop only if** the `claude/` docs or I1's report are missing.
- Don't push and don't touch the remote.

## Read first (in `~/solo/`)
- `claude/SOLO_BUILD_PLAN.md`
- `docs/sessions/session_I1_foundations.md`, especially "What is assumed", "Decisions I made" and "What I2
  should start with"
- `docs/EVENTS.md` and `docs/METRICS.md`

## Part 0 — CI from I1
I pushed I1 before this session.
- If `gh` is installed and signed in, read the latest run (`gh run list`, then `gh run view --log-failed`)
  and fix whatever failed. Windows' vendored OpenSSL is the likely one.
- If `gh` isn't available, say so and move on.
- Commit the fixes. I push.

## Decisions already made (don't reopen them)
1. **Flush every 5 seconds.** Also flush at once on lock, sleep, pause, quit, and any IPC request that reads
   data. A crash loses up to 5 s. (I1 measured 3× less CPU and 4× fewer writes than flushing every second.)
2. **Browsers fail closed until the extension arrives in I4.**
   - For browser apps (Safari, Chrome, Edge, Brave, Arc, Firefox, Opera, Vivaldi), record the app's time,
     but never a window title or URL. The time shows as "<browser> — page hidden".
   - A page's title and URL will be stored only once a URL is known from the I4 extension, passes the
     exclusion rules, and the window is known not to be private.
   - Don't read URLs with AppleScript: it adds an Automation prompt per browser.
   - Don't walk a browser's web-content Accessibility tree: it can switch on Chrome's accessibility mode and
     make Chrome heavier.
   - This closes I1's biggest gap: a bank page's title can't land.
3. **One binary.** `solo` with subcommands, where `solo daemon` is the daemon.
   - While the daemon runs, only it opens the store. The CLI talks to it over IPC.
   - The CLI opens the store directly only when no daemon is running.
   - One binary means one signing identity, one Keychain access rule and one Accessibility grant.
4. **A minimal app bundle**, `Solo Dev.app`:
   - bundle id `app.solo.dev`, with `LSUIElement` set so it has no Dock icon;
   - installed at `~/Applications/Solo Dev.app`;
   - signed with the self-signed identity **"solo dev"** that I created in my login keychain, so the
     Keychain access rule and the Accessibility grant survive rebuilds.

   If that identity isn't there, sign ad hoc and say that rebuilds will need re-granting.
5. **Login item through a LaunchAgent plist**: `~/Library/LaunchAgents/app.solo.dev.plist` with `RunAtLoad`
   and `KeepAlive`. (`SMAppService` needs macOS 13, and this Mac runs 12.) `solo install` and
   `solo uninstall` manage it with `launchctl bootstrap` / `bootout` on `gui/<uid>`.
6. **Idle after 5 minutes without input**, back-dated to the last input. It is not idle while another
   process holds a display-sleep power assertion (a call or a video): read them with
   `IOPMCopyAssertionsByProcess`.
7. **Be gentle with other apps.**
   - Never set `AXEnhancedUserInterface` or `AXManualAccessibility` on any app.
   - Read only shallow attributes of the focused window.
   - Electron apps (VS Code, Slack) and Chrome can switch on a heavy accessibility mode when probed deeply.

## What to build

**1. `crates/capture-macos`**, implementing `solo_capture::Watcher` with `objc2`. The core never depends on
it.
- **Frontmost app:** `NSWorkspace` activation notifications, plus the current app at start (bundle id and
  name).
- **Focused window**, through Accessibility on the frontmost app's process: title, `AXDocument` (file URL
  → path), edited flag, untitled flag.
  - Use AX observers (focused-window changed, title changed) rather than polling, with a slow fallback poll
    to catch what observers miss.
- **Edited flag:** find what's reliable per app. Candidates are the `AXEdited` attribute, the window's
  close button, "Edited" in the title, and VS Code's "●".
  - Check TextEdit, Preview, Pages, Keynote, Numbers, Word, Excel, PowerPoint, VS Code, Cursor and Notes,
    whichever are installed.
  - Record which app gives which signal in `docs/MACOS_SIGNALS.md`.
- **Untitled:** no `AXDocument`, plus a title matching the app's untitled pattern. Check the system's
  localised strings rather than hard-coding English.
- **Idle:** `CGEventSourceSecondsSinceLastEventType` (combined session state, any input), polled on a
  timer that has tolerance so the OS can coalesce wakeups.
- **Lock and unlock:** the `com.apple.screenIsLocked` / `com.apple.screenIsUnlocked` distributed
  notifications. Read the state at start from the session dictionary, so a missed unlock can't stop
  recording.
- **Sleep and wake:** `NSWorkspace` `willSleep` / `didWake`.
- **Clock jumps:** compare monotonic and wall time each tick, and send `ClockJump`.
- **Time zone:** the OS's local zone.

**2. `solo daemon`.**
- A main-thread run loop for the notifications, feeding a channel into a recorder thread.
- Heartbeats on change, plus a once-a-second tick (with timer tolerance) so events extend within I1's 5 s
  pulse. Flush every 5 s.
- **IPC:** a Unix socket in `~/Library/Application Support/solo/` (directory 0700, socket 0600). Check the
  peer's uid (`getpeereid`), and speak JSON lines.
  - Commands: `status`, `probe` (stream live events), `pause` / `resume`, `delete <range>`, `flush`, and
    the metrics queries the CLI needs.
- **At start:** open the store with the Keychain key, report the lock state, and apply retention daily.
- **On SIGTERM:** flush, then exit.
- **Without the Accessibility grant:** record app, idle, lock and sleep only (no titles). `solo status`
  then says how to grant it (Monterey: System Preferences → Security & Privacy → Privacy → Accessibility).
  Newer macOS wording is I5b's job.

**3. CLI subcommands:** `solo install`, `solo uninstall`, `solo status`, `solo probe` (live events, as
they're recorded). The existing commands go through IPC when the daemon runs.

**4. The budget harness:** extend `solo-budget` to attach to a running daemon's pid. It reports:
- CPU (average and p95, % of one core);
- memory (RSS);
- **wakeups per second** (`proc_pid_rusage`: interrupt and package-idle wakeups; this is the best battery
  proxy without root);
- SQLite page writes.

## The tests — this is the deliverable
Each should fail on a broken design. Unit tests run anywhere. The live end-to-end tests run only on a real
Mac with the permissions, behind `#[ignore]` and a runner script (`scripts/e2e-macos.sh`). Use fixture
files with **planted strings**.

1. **App switches:** AppleScript activates TextEdit, Finder, Preview and a browser in turn. Each app event
   lands with the right bundle id within 2 s.
2. **Document state in TextEdit:**
   - new document → untitled;
   - type → edited;
   - save to a temp path → that path, not edited;
   - type again → edited;
   - close without saving.

   Preview opening a PDF fixture → its path. Any other installed apps from `MACOS_SIGNALS.md`, each with
   its result.
3. **Excluded apps:** Keychain Access (on the default list) frontmost with a planted window title. No
   stored event names it, its title isn't in the file, and the time counts as excluded.
4. **Browsers fail closed:** Safari, and Chrome if installed, open a local page whose title is a planted
   string. The title and URL are never stored (decrypted pages, WAL, raw bytes), and the time lands under
   the browser as "page hidden".
5. **Redaction live:** a document whose file name holds an email address and a card-like number lands
   redacted.
6. **Lock and sleep, injected:** posted lock/unlock notifications. Nothing is recorded while "locked", and
   recording resumes after "unlock". Sleep and wake are tested through the watcher's handlers with
   injected events.
7. **Crash and restart:** `kill -9` the daemon under launchd. It's restarted, the store passes its
   integrity checks, and at most 5 s is lost.
8. **IPC:** socket and directory permissions are right, a connection from another uid is refused (unit
   test on the peer check), and a pause through IPC records nothing.
9. **Budget, 60 minutes,** measured from outside on this Mac. The workload is an app switch about every 6 s
   across six apps, typing in TextEdit, a browser left open on a page, then 15 minutes with no input (idle
   must start at 5 minutes).
   - Targets for the daemon: **under 0.5% of one core on average, under 30 MB, under 2 wakeups a second.**
     Also report against the public promise of 1% and 100 MB.
   - If it misses, explain why rather than loosen the target.
10. **It doesn't make other apps heavier.** With VS Code or Slack, and Chrome, frontmost in turn, compare
    each app's CPU over 5 minutes with the daemon running and with it stopped. The difference must be
    within noise. Say if any app switched on its accessibility tree.
11. **Everything from I1 still passes**, including the mutation check.

## Rules
- **No secrets in source**, ever.
- **Subagents:** up to three for disjoint work, for example the budget harness extension while you write
  the watchers. Use `mechanic-sonnet` for mechanical work. You own the watcher design, the daemon and the
  privacy behaviour.
- **Out of scope:** Windows capture (I3), the browser extension (I4), contexts and AI (I5), any UI beyond
  the CLI, MCP, licensing. If you're tempted to start any of them, note it instead.

## Output
1. Committed code, with the README updated: how to build, install the daemon, grant Accessibility, use
   `solo probe`, and run the e2e and budget scripts.
2. `docs/MACOS_SIGNALS.md`: which signal works in which app.
3. **`docs/sessions/session_I2_mac_capture.md`**:
   - **What is proven:** each test, pass, fail or skipped (with why), and how you know it can fail.
   - **What is assumed and not yet proven**, including CI.
   - **Decisions I made** while running unattended, each with its reason.
   - **Budget numbers:** daemon and other-apps comparison, on this Mac.
   - **My real-day checklist.** The exact steps for me:
     - install;
     - grant Accessibility to `Solo Dev.app`;
     - work a normal day;
     - lock and unlock once, sleep and wake once;
     - at night run the commands that print the day's budget and metrics, and paste them into
       `docs/dogfood.md`.
   - What I3 (Windows) and I4 (extension) should start with.
