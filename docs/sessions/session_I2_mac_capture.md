# Session I2: Mac capture and the daemon

13 October 2026, on the old MacBook Air (Intel Core i5-5350U, 2 cores / 4 threads, 8 GB,
macOS 12.7.6), meant to be unattended. Builds the macOS watcher, `solo daemon` with its local
socket and login item, `solo probe`, the budget harness's attach mode, and the planted
end-to-end tests. Part 0 fixed the one thing I1's first CI run hid.

**Headline.** solo now records real use on this Mac. The daemon follows the frontmost app,
idle (5 minutes, back-dated to the last input, held off by calls and videos), lock, sleep and
clock jumps, through I1's core, into the encrypted store. It flushes every 5 s, talks to the
CLI over a private Unix socket, and runs as a LaunchAgent that launchd restarts after `kill -9`
(283 ms later, 5.0 s lost). Browsers fail closed in the core and in the watcher: a page title
with a planted string, in a real Chrome, never reached the file. Every new piece of the design
is guarded by the mutation check (43 mutations, 20 of them new). Over an hour under launchd,
with a real Keychain key, the daemon used **0.038% of one core, at most 9.2 MB and 0.91
wakeups a second**, inside the targets (0.5%, 30 MB, 2/s) by 13×, 3× and 2×.

**What could not be done here, and why.** Accessibility was **not granted** to the terminal
this session ran in (nor Automation of TextEdit, Preview or Safari), and Solo Dev.app can't be
granted without a person. So no other app's window title or document could be read on this
Mac. I proved the Accessibility code another way: a process may always read its own windows,
so `appkit_live` drives real NSDocument windows through the real watcher, AX calls and
observers, recorder and encrypted store (untitled → edited → saved with a planted email and card
number in the file name, stored redacted → edited → closed; an excluded app and a browser never
read; lock and sleep recording nothing). The live tests against TextEdit and Preview, and the
budget's Accessibility share, are written and wait for the grant: they are on your checklist.

Two more things got in the way. **The "solo dev" signing key asks codesign for permission each
time**: the first signing in this session showed a Keychain dialog nobody could answer. I
killed it, and builds made unattended are now signed ad hoc. **Someone used the Mac** during
the session, and another Claude Code session drove a headless Chrome (mpire's screenshot
scripts) the whole time: the UI tests now refuse to start while the Mac is in use, and the
budget workload pauses its switching when someone types.

## Part 0: CI from I1

`gh` is installed and signed in. I1's first run (`38393146227`, pushed 13 Oct 11:51) passed
every job on all four OSes. One step had failed underneath `continue-on-error`: the **Windows
budget harness** (`Error configuring OpenSSL build`). Under `shell: bash` (Git Bash), `perl`
is MSYS Perl, which OpenSSL's `Configure` refuses for MSVC; the Test step runs under pwsh,
where Strawberry Perl comes first, so it built. Fixed in `8a35e5c`: `OPENSSL_SRC_PERL` pins
Strawberry Perl for every Windows step, and the budget harness is built in its own step so a
build failure fails the job (only the noisy numbers are tolerated). **Unverified until you
push.** Also seen in that run, all passing: the real key store on macOS Intel, Apple Silicon
and Windows; budget 0.055% CPU / 5.1 MB on macOS Intel, 0.021% / 7.3 MB on Apple Silicon,
0.017% / 7.9 MB on Linux; `minos 12.0` on both Mac images.

## What was built

| piece | where | what it does |
|---|---|---|
| browsers fail closed | `crates/core/src/privacy` | a browser's window never keeps a title, URL or path (after the private and excluded-domain checks, which still exclude it); pages land only through the extension's browser bucket (I4). 56 browser ids for macOS and Windows. Rendered as "<browser> — page hidden" |
| the watcher | `crates/capture-macos` | `core.rs`: the state machine, behind an `Os` trait, so the whole design runs on any OS with a fake OS. `afk.rs`: idle with back-dating and bridging. `doc.rs`: path, edited, untitled per app. `clock.rs`, `assertions.rs`. `macos/`: NSWorkspace, distributed notifications, AX reads and observers, the 1 s timer with 0.5 s tolerance, all on the main run loop |
| the daemon | `crates/daemon` | one recorder thread owns the store; watcher signals, the tick and socket requests reach it on one channel. Socket server and client, JSON lines, probe, one-daemon-per-store lock, SIGTERM handling, host name, LaunchAgent plist and `launchctl` |
| the CLI | `crates/cli` | `solo daemon`, `install`, `uninstall`, `probe`; `status` shows the daemon; every data command goes through the socket while the daemon runs, and opens the store directly (under the same lock) otherwise |
| budget | `crates/budget/src/attach.rs` | `solo-budget --pid`: CPU (average, p95), RSS and footprint, interrupt and package-idle wakeups (`proc_pid_rusage`), SQLite page writes from the daemon's status |
| tests | `crates/testkit`, `crates/e2e`, `crates/capture-macos/tests/appkit_live.rs`, `crates/daemon/tests/ipc.rs` | the page decryptor shared by every crate; 8 planted end-to-end tests; the in-process AppKit test; socket tests |
| scripts | `scripts/` | `bundle-macos.sh`, `install-macos.sh`, `e2e-macos.sh`, `budget-macos.sh`, `other-apps-macos.py` |
| docs | `docs/` | `MACOS_SIGNALS.md` (new), `EVENTS.md` (browsers, afk stamping, flushing, the socket), README |

## What is proven

"Caught" means `scripts/mutation-check.py` broke that part of the design on purpose and the
named tests failed. **Final run: 43/43 caught** (20 new for I2). I1's 23 are all still caught.

### The tests the brief asked for

| # | test | result on this Mac | how we know it can fail |
|---|---|---|---|
| 1 | **App switches** (`e2e_1`): TextEdit, Finder, Preview and Chrome activated in turn, twice | **pass**: every switch landed with the right bundle id; latencies 13–47 ms, and 1.03 s for the very first (the daemon's first look) | it asserts each arrives within 2 s and is stored |
| 2 | **Document state in TextEdit**, and Preview with a PDF (`e2e_2`) | **skipped: no Accessibility** for the terminal, and Automation of TextEdit and Preview never approved. The same states are **proven in-process** on real NSDocument windows (`appkit_live`: untitled → edited → saved path → edited → closed) | caught: the close button ignored; untitled ignoring `AXDocument` |
| 3 | **Excluded app** (`e2e_3`): Keychain Access frontmost | **pass** (after a fix to the test): the first two runs failed with "Keychain Access never came to the front", but the test was wrong, not the app: it asked `NSWorkspace` for the frontmost app from a thread with no run loop, which keeps answering with the app that was in front at first use. It now asks LaunchServices (`lsappinfo`). Checked: no stored event names it, no byte of the file (pages, WAL, raw) holds "keychain", its time is one excluded event. The planted *window title* part needs Accessibility (without it nothing reads titles at all); in-process, an excluded app's planted title is never read nor stored | caught: excluded apps recorded (I1); the watcher reading excluded windows |
| 4 | **Browsers fail closed** (`e2e_4`, core `privacy.rs`): a page with a planted title and path in a separate Chrome instance; Safari and Chrome windows with planted titles and URLs into the store | **pass**: Chrome's time is recorded (≥ 4 s), the planted title and URL are in no decrypted page, WAL frame or raw byte, nor in the probe. Core: with no extension, no window title, URL or path of a browser lands, and a non-browser title in the same run proves the scans see titles | caught: browser windows keeping their page; the watcher reading browser windows |
| 5 | **Redaction live** (`e2e_5`): a file whose name holds an email and a card number | **skipped** (no Accessibility, no Automation of TextEdit). **Proven in-process**: the saved NSDocument's path and title land as `report [email] [number].txt`, and neither planted string is in the file | caught: no redaction (I1) |
| 6 | **Lock and sleep, injected** (`e2e_6`, `appkit_live`, unit tests) | **pass**: posted lock (the daemon's test-only names, same handler); nothing covers any instant inside the lock; one locked interval spans it; TextEdit recorded again after the unlock. Sleep and wake through the watcher's own handler (`macos::post(MacEvent::WillSleep)`) in `appkit_live`: asleep time recorded, nothing during it | caught: the watcher sending while locked; the lock state at start ignored; recording while locked (I1) |
| 7 | **Crash and restart** (`e2e_7`): `kill -9` under launchd | **pass**: restarted 283 ms later with a new pid, `quick_check` and `cipher_integrity_check` pass, **5.0 s lost** (5031 ms between the kill and the last stored instant; the bound is a 5 s flush plus a 1.5 s tick) | caught: no flush every 5 s; KeepAlive off |
| 8 | **IPC** (`e2e_8`, `daemon/tests/ipc.rs`, `server::tests`) | **pass**: directory 0700, socket 0600, database and WAL 0600; `solo pause` through the socket records nothing until `solo resume`; a second daemon on the same store refused; a malformed request answered with an error. **Another user's connection is refused**: unit test on the peer check (this Mac has no second user) | caught: any user may connect; socket readable by everyone; directory not private; a second daemon allowed |
| 9 | **Budget, 60 minutes** | **pass**: 0.038% of one core on average (p95 0.055%), RSS max 9.2 MB, 0.91 interrupt wakeups a second (p95 1.17), 23.7 SQLite pages a minute. The hour was mostly real use (someone was at the Mac) plus 23 scripted switches, and has no Accessibility share (not granted). Details below | the harness exits non-zero when a target is missed |
| 10 | **Other apps not heavier** | **within noise, and the run can't show more yet**: Claude.app (the Electron app here; VS Code and Slack aren't installed) 3.91% of one core with the daemon, 2.95% without; a separate Chrome 1.27% with, 2.58% without. The differences go both ways, and someone used the Mac during most of the four 5-minute windows. Without the grant the daemon makes no AX call to any app, and it never reads a browser at all, so neither app could switch on its accessibility tree. Re-run `scripts/other-apps-macos.py` after the grant (checklist) | — |
| 11 | **Everything from I1 still passes**, mutation check included | **pass**: all I1 tests, the three persona replays reproduce their keys with browsers failing closed, 23/23 I1 mutations caught | — |

### Also proven

- **The in-process AppKit test** (`appkit_live`): passed (27 window reads, 7 AX notifications
  received, excluded 1.9 s, locked 2.8 s, asleep 1.0 s, no planted string in any byte). One
  run inside `e2e-macos.sh` failed at "after typing" while someone was using the Mac and the
  focus moved; each step now waits for its state (up to 6 s, keeping the test in front). The
  final run, with the Mac left alone: pass (17 window reads, 7 notifications).
- **The final e2e run**, with the Mac left alone: tests 1, 4, 6, 7 and 8 pass again (app
  switches 9–308 ms; `kill -9` restarted 2.06 s later, 2.6 s lost), 2 and 5 skip for
  Accessibility, and 3 passes once fixed (above).
- **The watcher's design, with a fake OS** (`capture-macos/src/core.rs`, 9 tests): what's sent at
  start (the lock state from the session, the app, its window, idle); nothing sent and nothing
  read while locked or asleep; a missed unlock caught from the session within 30 ticks;
  browsers and excluded apps never read and never observed; without Accessibility only app,
  idle, lock and sleep, and the grant picked up later without a restart; the window polled
  every 5th tick and read at once after a notification; a failed read keeps the last window of
  the same app; lock, unlock, sleep, wake, and fast user switching combined into one state;
  clock jumps; display assertions asked about only past the timeout.
- **Idle** (`afk.rs`, 8 tests, replayed through the core's pulse rules): idle starts at the last
  input once 5 minutes pass, and not before; a 4-minute read stays one active event (nothing is
  sent during the pause, then a bridge); input after idle ends it at that instant; a video keeps
  the user active until it stops; idle at start begins at the start; nothing is stamped before
  an unlock; a tick 20 minutes late still covers the idle without a gap; timestamps never go
  back. Caught: no back-dating; no bridging.
- **Which assertions mean a call or a video** (`assertions.rs`): an app's display assertion
  counts, also on an app's behalf; caffeinate, Amphetamine and the like don't, nor a script's
  headless browser (one ran on this Mac all session and briefly fooled the first version).
  Caught: keep-awake tools counted.
- **Document signals** (`doc.rs`): file URLs to paths (percent-decoding, `localhost`, only
  `file:`), edited in signal order, untitled patterns in English and German, for AppKit, VS
  Code and Office. Caught: both. **Clock** (`clock.rs`): steps detected with their sign; a
  late tick, a night asleep, NTP slewing and noise never are. Caught.
- **The daemon's flush policy** (`service.rs`, unit): not before 5 s, at 5 s; at once on lock,
  sleep, pause and quit, and before a request that reads data, but not before one that doesn't.
  A store that can't open records nothing, keeps nothing in memory, and says why in status.
  Caught: no 5 s flush; lock not flushing; reads not flushing; stopping losing the batch.
- **The probe shows what is stored, never the raw observation** (`ipc.rs`): an excluded app
  shows as `excluded` and is never named, a browser window as "page hidden", an email as
  `[email]`.
- **Wipe through the daemon** deletes the database and the key, and recording goes on into an
  empty store with a new key.
- **The LaunchAgent plist** passes `plutil -lint`, escapes paths, keeps `RunAtLoad`,
  `KeepAlive` and `LimitLoadToSessionType = Aqua`. Caught: KeepAlive off.
- **The daemon live**, by hand on this Mac: `solo daemon` in a scratch store, `solo status`
  (accessibility not granted, with the Monterey wording to fix it), `solo probe` showing Finder
  and Terminal switches as they happened, SIGTERM flushing and stopping, `solo timeline`.
- **The real login item with the real Keychain**: the bundle's `solo install` created a key in
  the login Keychain (a test account), launchd started the daemon, and it read the key with
  no dialog; `solo uninstall` and `solo wipe --yes` (the same binary) removed the plist, the
  database and the key, again with no dialog. Nothing of it is left on this Mac.
- **The daemon never shows a Keychain dialog**: given a key owned by another binary (so
  reading it needs your approval), the daemon started, raised no dialog (no SecurityAgent, the
  frontmost app untouched), recorded nothing, and `solo status` said `STORE NOT OPEN` with
  the reason.

## What is assumed and not yet proven

- **Every other app's window**: no window of TextEdit, Preview, Word, Excel, PowerPoint, Notes,
  VS Code or Cursor was read on this Mac (no grant). The in-process test proves AppKit's own
  code path, which TextEdit, Preview and Office's NSDocument classes use (their `Info.plist`s
  declare NSDocument classes), but each app may differ. `docs/MACOS_SIGNALS.md` marks every row
  live, declared or expected.
- **The Accessibility share of the budget**: without the grant the daemon made no AX calls, so
  the 60-minute numbers are app, idle, lock and sleep only. AX adds about three reads per window
  change and one poll of three to five attributes every 5 s on the frontmost app; the
  in-process test's first read took 18 ms. To be measured after the grant.
- **Other apps not made heavier**: without the grant the daemon touches no other app, so the
  comparison could only measure noise. Re-run `scripts/other-apps-macos.py` after the grant;
  no browser is ever read, so the Chrome row should stay flat whatever happens.
- **Real lock and sleep**: only injected. The real notification names, the session dictionary
  read at start and its 30-tick reconciliation are wired to the same handler but were never
  seen live (nobody may lock this Mac). On your checklist.
- **Idle with real input**: nobody typed during the measured runs, so the live idle was "idle
  since before the start" throughout; idle starting at 5 minutes is proven in unit tests only.
  Unlock counts as activity (Touch ID or a Watch may unlock without a key press).
- **A video in Safari**: WebKit's media processes may hold the display assertion without
  `AssertionOnBehalfOfPID`; then Safari video time would count as idle after 5 minutes. Check
  with `cargo run -p solo-capture-macos --example assertions` while a video plays.
- **"Always Allow" after a rebuild adds that build to the key's partition list.** That is how
  macOS behaves for keychain prompts, but I couldn't click it. If not, every rebuild would ask.
- **Heartbeat cadence and jitter on a real day** (I1's assumption, still open): the tick ran with
  a 0.5 s tolerance; the status shows the longest gap between ticks and the late ones, so the
  first real day will say whether App Nap or load stretches it.
- **CI**: the new crates build and their tests run on Linux, Windows and both Macs only in CI,
  which I can't run. The macOS-only code is behind `cfg`; the daemon's socket code compiles on
  Linux (peer credentials through `SO_PEERCRED`) and is skipped on Windows (named pipes are
  I3's). The Windows Perl fix is unverified until you push.

## Decisions I made

1. **Browsers fail closed in the core, not only in the watcher.** The watcher never reads a
   browser's window, and the core also strips any browser window's title, URL and path. A
   future watcher (or a bug) can't leak a page title; I1's persona keys were unaffected (their
   browser windows already carried no doc), and the I1 privacy test still finds its page titles,
   through the browser bucket. Private and excluded-domain windows stay `Excluded` rather than
   merely hidden.
2. **Idle is stamped AW-style without changing the core.** I first gave the afk bucket a
   305 s pulse, then reverted it: a tick more than 305 s late would have lost the back-dated
   span. The watcher instead stamps afk heartbeats at the last input and bridges known states
   with heartbeats 4 s apart (EVENTS.md). The core's contract is unchanged.
3. **A call or a video means an app's display assertion**: an app LaunchServices knows (itself
   or on whose behalf it was taken), not caffeinate and its kind, not a headless browser. The
   assertion list is read only when input is older than 5 minutes.
4. **Lock**: the real `com.apple.screenIsLocked`/`Unlocked` names, plus fast user switching as
   lock; the session dictionary at start and every 30 s. **Tests post their own names**
   (`app.solo.test.screenIsLocked`, observed only with `--test-notifications`, and then the
   30 s reconciliation is off): posting the system's names would make Slack, Teams or a VPN
   client react to a lock that didn't happen.
5. **One timer.** The watcher's 1 s tick (0.5 s tolerance) also drives the recorder's work (an
   `on_tick` hook), so the daemon has one periodic wakeup. The window is polled every 5th tick;
   AX notifications only mark it dirty, so a burst costs one read.
6. **The monotonic clock is `CLOCK_MONOTONIC`** (it counts through sleep on macOS; Rust's
   `Instant` doesn't). A jump is a change of 2 s or more in the wall-minus-monotonic offset
   between consecutive ticks, so slewing never adds up to one.
7. **Gentle AX**: one 0.5 s timeout for every call (set on the system-wide element), a 10 s
   back-off for an app that times out, no reads of `AXEdited` beyond the window and its close
   button, and `AXDocument` kept only as a `file://` path.
8. **Untitled** reads AppKit's own "Untitled" (Document.strings) and "Edited"
   (AutosaveButton.strings) in the user's language, plus English; VS Code's and Office's names
   are English for now.
9. **The daemon never shows a Keychain dialog** (`SecKeychainSetUserInteractionAllowed(false)`):
   a key it may not read leaves it running without a store, saying why in `solo status`, and
   retrying every minute. `solo install` reads or creates the key in the foreground first,
   where you can approve it.
10. **The "solo dev" identity is used only from a terminal.** `codesign` showed a Keychain
    dialog for its private key in this session (the pre-session "Always Allow" evidently didn't
    stick). Unattended runs sign ad hoc (`SOLO_SIGN=auto`); the README has the one-time fix.
11. **Stores and sockets**: the database decides the data directory; the socket
    (`solo.sock`) and `daemon.lock` sit beside it, so each store has its own daemon. umask 077
    for everything solo creates. The socket path must fit macOS's 103 bytes (checked, with a
    clear error); the e2e tests use short `/tmp` scratch directories for that reason.
12. **The CLI opens the store directly only under the same lock**, so a starting daemon and the
    CLI can't write at once. The fixture commands (`ingest`, `key`) refuse a store a daemon owns.
13. **The host name** is the Mac's local host name, saved in the store on first open and used
    from then on, so renaming the machine doesn't split its history.
14. **Probe** streams changes by default (`--all` adds extensions), each with the stored data
    and a one-line summary; never the raw observation.
15. **Wipe through the daemon** keeps recording into a fresh store with a new key; `solo
    uninstall` is how to stop.
16. **No `ProcessType` in the plist** (launchd's default, light limits), and
    `LimitLoadToSessionType = Aqua`. `Background` could stretch the 1 s tick past the 5 s pulse;
    the status counts late ticks so a real day can tell.
17. **Wakeups headline = interrupt wakeups.** Package-idle wakeups are a subset of interrupt
    wakeups (my first brief to the subagent added them, which double-counts; fixed). Both are
    reported.
18. **The UI tests refuse to start while someone used the Mac in the last 60 s**, and the
    budget workload pauses its switching while someone types: a person at the Mac must never
    lose the focus to a test.
19. **The in-process AppKit fixture closes a document and then focuses an empty window**:
    in a test process without `NSApp.run`, AppKit keeps a closed window as the key window, still
    answering AX, which a real app doesn't. An empty, untitled-less window reads exactly like no
    window, which is what the watcher stores in both cases.
20. **Subagents**: one `mechanic-sonnet` run for the budget harness's attach mode (disjoint
    crate, written to a full spec). I read its diff, fixed the wakeup sum, and re-ran its tests.
    I wrote the watcher, the daemon, the privacy change, every other test and the docs.
21. **Power assertions are listed every 5th tick while the user is past the timeout**, and
    always on the look that would turn them idle (so a video is never taken for idle). Listing
    them costs about 0.2 ms of CPU and an IPC to powerd; once a second while idle was needless.
    Mutation 43 keeps the look-that-turns-idle check.
22. **Exam and kiosk browsers are browsers** (Safe Exam Browser, Respondus LockDown Browser):
    Safe Exam Browser was frontmost during the measured hour, and a browser not on the list
    would have its page titles read once Accessibility is granted. The list is a deny-list;
    `docs/MACOS_SIGNALS.md` says to add new ones.

## Budget numbers (this Mac)

### The daemon, 60 minutes, measured from outside

The release build in an ad-hoc-signed Solo Dev.app, run by launchd (a test label), with a real
Keychain key (a test account), the 5 s flush and the 1 s tick. `solo-budget --pid` sampled it
once a second from 15:27:30 to 16:27:34.

| | measured | internal target | public promise |
|---|---|---|---|
| **CPU, average** | **0.038% of one core** (0.009% of the machine) | < 0.5% | < 1% |
| CPU per 5 s window | p50 0.037%, p95 0.055%, max 0.095% | | |
| **memory** | **RSS p50 6.0 MB, p95 8.1 MB, max 9.2 MB**; footprint max 3.8 MB | < 30 MB | < 100 MB |
| **wakeups** | **0.91 a second** from interrupts, 0.39 of which woke the idle package; p95 per 5 s 1.17 | < 2/s | |
| writes | 1,424 SQLite pages (23.7 a minute, about 98 KB a minute of logical WAL writes, ~140 MB a day if it ran 24 h); OS physical writes 1 KB a minute | | |

**Verdict: PASS**, against every internal target and the public promise.

**What the hour actually was.** The scripted workload (an app switch every 4–8 s across
TextEdit, Finder, Preview, Notes, Safari and a separate Chrome on a local page) only switched
when nobody had touched the Mac for 3 minutes, so it would never take the focus from a
person. Someone used the Mac for most of the hour (switching paused 2,540 s of the 2,700 s
switching phase), so this measured **real use** (Claude, Safe Exam Browser, RStudio, Chrome)
plus 23 scripted switches: the daemon recorded 77 app switches in the hour (71 per active
hour), 1:04 active and 0:12 idle. In the quiet phase the person touched the Mac at 16:19:10
and left: the daemon recorded idle **from 16:19:10, the last input**, to 16:31:16, back-dated
as designed. Also running during the hour: another Claude Code session (mpire's screenshot
scripts, a headless Chrome) and, for about 4 minutes, a full `cargo test` here.

**The tick held the pulse.** 4,585 ticks in 76 minutes; the longest gap 4.0 s, 11 ticks more
than 2 s late, none past the 5 s pulse, so no event was split by a late tick. (I1's
assumption; the first real day checks it again.)

**Not in these numbers:** Accessibility (no window reads or observers without the grant) and
typing by script (it needs Accessibility or Automation). I restarted the run once after
6 minutes, when I changed the assertion polling (decision 21), so these numbers are for the
final build.

**Against I1.** I1's harness ran the core alone at 0.052% (flushing every second) and 0.018%
(every 5 s), 4.9 MB. The whole daemon (watcher, socket, recorder, 5 s flush) runs at 0.038%:
the capture adds about 0.02% of a core. Memory doubles to 9 MB because AppKit and Foundation
are loaded; still a third of the 30 MB target.

### Other apps

`python3 scripts/other-apps-macos.py --minutes 5`, 17:00–17:22, with a test daemon under
launchd. Each app was kept frontmost for 5 minutes with the daemon running, then stopped; CPU
is the whole process tree's (helpers and renderers included), from `ps`.

| app | daemon running | daemon stopped |
|---|---|---|
| Claude.app (Electron) | 3.91% of one core | 2.95% |
| Chrome, a separate instance on a local page | 1.27% | 2.58% |

Noise, in both directions: someone used the Mac during most of each window (the script paused
its re-activation for 220–300 s of each 300 s). The daemon made no AX call to either app (no
grant), and never reads a browser by design. The meaningful run is after the grant.

## Dependencies and licences

New third-party crates, all macOS-only and from one project (objc2): `objc2` 0.6.5, `block2`
0.6.2, `objc2-encode` 4.1.0, `objc2-foundation` 0.3.2 (MIT); `objc2-app-kit`,
`objc2-core-foundation`, `objc2-application-services`, `objc2-core-graphics`,
`objc2-core-services`, `objc2-io-kit`, `objc2-io-surface`, `objc2-security` 0.3.2 and
`dispatch2` 0.3.1 (Zlib OR Apache-2.0 OR MIT). `libc` (MIT OR Apache-2.0) and `chrono` were
already in the graph. `cargo deny check`: advisories ok, bans ok, licenses ok, sources ok.

## My real-day checklist

Do these in order on this Mac.

**Once, before installing** (each opens one dialog; that's expected now that you're there):

1. Let `codesign` use the "solo dev" key for good, so the Accessibility grant survives rebuilds:
   ```sh
   cp /bin/ls /tmp/ls-sign && codesign -s "solo dev" -f /tmp/ls-sign
   ```
   In the dialog, enter your login password and choose **Always Allow** (not Allow). Run it a
   second time: it must not ask again.

**Install** (from `~/solo`, in Terminal):

2. ```sh
   git pull   # if you pushed from elsewhere
   scripts/install-macos.sh
   alias solo="$HOME/Applications/Solo Dev.app/Contents/MacOS/solo"
   ```
   It builds, signs with "solo dev", installs `~/Applications/Solo Dev.app` and starts the
   daemon. If macOS asks whether "solo" may use your confidential information stored in "solo"
   in your keychain, enter your password and choose **Always Allow**. It ends by printing the
   daemon's status: `accessibility: NOT granted` is expected at this point.

**Grant Accessibility to Solo Dev.app**:

3. System Preferences → Security & Privacy → Privacy → Accessibility → click the lock → tick
   **Solo Dev** (if it isn't listed: **+**, then `~/Applications/Solo Dev.app`). Within 30 s:
   ```sh
   solo status      # accessibility: granted
   solo probe       # switch apps, open a document, type: you should see app and window events
   ```
   Ctrl-C ends the probe. While you're here, check the rows in `docs/MACOS_SIGNALS.md`: open a
   saved and an unsaved document in TextEdit, Preview, Word, Excel and PowerPoint, and note
   what the probe's window lines say (the path, `[edited]`, `[untitled]`).

**Work a normal day.** Nothing to do; `solo status` any time.

4. **Lock and unlock once**: Ctrl-Cmd-Q, wait a minute, unlock. **Sleep and wake once**: Apple
   menu → Sleep, wait a minute, wake. Then `solo timeline --day today` shows a `locked` and an
   `asleep` stretch.

**At night**, in Terminal:

5. ```sh
   solo status > /tmp/solo-status.txt
   PID=$(launchctl print gui/$(id -u)/app.solo.dev | awk '$1 == "pid" {print $3; exit}')
   target/release/solo-budget --pid $PID --duration 600 \
       --socket "$HOME/Library/Application Support/solo/solo.sock" --label "end of day, 10 min"
   solo metrics --day today
   solo timeline --day today | tail -40
   ```
   Paste all four outputs into `docs/dogfood.md` under today's date, with anything that
   annoyed you. (`cargo build --release -p solo-budget` first if `target/release/solo-budget`
   is missing.) The status's watcher line (ticks, longest gap, late ticks) is what the next
   session needs to check the pulse and jitter assumptions.

6. **The tests that need the grants** (any evening, when you can leave the Mac for 5 minutes):
   grant Terminal Accessibility too, run
   `osascript -e 'tell application "TextEdit" to get name'` and the same with `"Preview"`
   (click OK each time), then `scripts/e2e-macos.sh` and `scripts/budget-macos.sh 60 15` and
   `python3 scripts/other-apps-macos.py`. Each prints its numbers; paste them into
   `docs/dogfood.md` too.

7. Push, so CI runs the Windows fix and the new crates.

To stop: `solo uninstall` (the data stays) and `solo wipe --yes` (data and key gone).

## What I3 (Windows) should start with

1. **Read CI first**: the Windows Perl fix (`8a35e5c`) and the new crates on Windows (the
   daemon's socket module is Unix-only; `solo daemon` there says I3 is due).
2. **The same seams**: implement `capture_macos::core::Os` for Windows, or lift `core.rs`,
   `afk.rs`, `clock.rs` and `doc.rs` into a shared crate first; they are pure and already
   tested. The Windows OS calls: foreground-window events (`SetWinEventHook`), UI Automation for
   the focused window's name and document (shallow, like macOS), `GetLastInputInfo` for idle,
   `WTSRegisterSessionNotification` for lock, power broadcasts for sleep.
3. **IPC on Windows**: a named pipe with an ACL for the current user only, the same JSON lines
   (`proto.rs` is OS-free), and the same one-daemon lock (a named mutex).
4. **Browsers fail closed** works already: `chrome.exe`, `msedge.exe`, `firefox.exe` and the
   others are on the list.
5. **Office's saved flag through COM** where available; the untitled names here are English.
6. **The planted tests in PowerShell**, mirroring `crates/e2e/tests/macos.rs`.

## What I4 (the extension) should start with

1. Pages land **only** through the `browser` bucket now: the extension's tab heartbeats
   (`BucketRef::browser(watcher, host, browser_app_id)`) carry the URL, title and private flag;
   the core applies the domain rules and redaction. A browser's `window` events stay hidden, so
   the doc and domain come from the browser event (METRICS.md 1.3 already joins them).
2. The native messaging host should feed the daemon over its socket (a new `Request` variant
   for browser heartbeats, or a separate local socket), never write the store itself.
3. The probe already shows browser events; `solo probe --all` is the first check.
4. Safari stays for Phase C.

## Out of scope, noted, not started

Windows capture, the extension, contexts and AI, any UI beyond the CLI, MCP, licensing.
