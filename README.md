# Kudu

A local agent that understands how one person works across every app on their laptop, and
keeps it on the laptop. [yourkudu.com](https://yourkudu.com).

This repository is the Rust workspace. Session I1 built the floor: the event model, the
encrypted store, the privacy rules, the metric queries, and the three ways every later session
is tested (synthetic persona weeks with answer keys, planted privacy traps, and a
resource-budget harness). Session I2 made it real on macOS: a daemon that records the
frontmost app, the focused window and its document, idle, lock and sleep, installed as a
login item, with a live probe. Session R1 gave everything its name, from one place. Session I3
made it real on Windows, with the same design and the same daemon. Session I4 added the
browser extension for Chrome, Edge, Brave and Arc, so a browser's time shows its page instead
of "page hidden", and the tool registry (`kudu tools`). Session I5 added contexts and activity
types: proposed contexts you confirm, rules first, a small local model in a sandboxed sidecar
for the rest, a label tool and an eval ([docs/CONTEXTS.md](docs/CONTEXTS.md)).

| crate | what it is |
|---|---|
| `crates/brand` (`kudu-brand`) | every name the product leaves on a machine or shows a person, dev and release; no dependencies |
| `crates/capture` (`kudu-capture`) | what watchers observe, and the `Watcher` trait |
| `crates/watcher` (`kudu-watcher`) | the watcher's design, shared by both OSes and tested with a fake OS: the state machine, idle with back-dating, clock jumps, document signals |
| `crates/capture-macos` (`kudu-capture-macos`) | the macOS watcher: NSWorkspace, Accessibility (shallow, observers first), idle, lock, sleep, clock jumps |
| `crates/capture-windows` (`kudu-capture-windows`) | the Windows watcher: out-of-context window-event hooks, captions, Office's document through COM, idle, lock, sleep (Modern Standby included), clock jumps |
| `crates/core` (`kudu-core`) | heartbeat merge (with title churn folded), encrypted store, privacy, pause/delete/export/wipe, metrics, the tool registry (`tools.json`) |
| `crates/daemon` (`kudu-daemon`) | `kudu daemon`: the recorder thread, the local socket (a named pipe on Windows), the login item and its supervisor on Windows, the move from the old dev install, the browser extension's native-messaging host and its registration with each browser |
| `extension/` | the browser extension (Manifest V3, plain JavaScript): the tab in front, private and excluded pages dropped before anything leaves the browser ([docs/BROWSER_EXTENSION.md](docs/BROWSER_EXTENSION.md)) |
| `crates/cli` (`kudu-cli`) | the one binary, `kudu`: `kudu daemon` and every command |
| `crates/fixtures` (`kudu-fixtures`) | three synthetic persona weeks with independent answer keys and planted traps, and each week's true contexts and activity types |
| `crates/classify` (`kudu-classify`) | I5: the context suggester, the model sidecar's client and batch job, the power gate, the label session, the eval |
| `crates/model` (`kudu-model`) | I5: the model sidecar, llama.cpp behind stdin and stdout; its own workspace (`scripts/build-model-sidecar.sh`) |
| `crates/budget` (`kudu-budget`) | measures CPU, memory, wakeups and writes: of the core under load, or of a running daemon (`--pid`) |
| `crates/testkit` (`kudu-testkit`) | test-only: an independent SQLCipher page decryptor and byte scans |
| `crates/e2e` (`kudu-e2e`) | planted end-to-end tests on real apps (all ignored; `scripts/e2e-macos.sh`, `scripts\e2e-windows.ps1`), and the `test-window` app the Windows tests use |

Every name (the app, the bundle id, the folders, the files, the env-var prefix) is in
[docs/BRAND.md](docs/BRAND.md), with where it lands on a machine. The signals and which app
gives which are in [docs/MACOS_SIGNALS.md](docs/MACOS_SIGNALS.md) and
[docs/WINDOWS_SIGNALS.md](docs/WINDOWS_SIGNALS.md). The contract is in
[docs/EVENTS.md](docs/EVENTS.md) and every metric's definition in
[docs/METRICS.md](docs/METRICS.md). Session reports are in [docs/sessions/](docs/sessions/).

## Build

Needs Rust stable (1.89 or newer), a C compiler and Perl (for the vendored OpenSSL that
SQLCipher uses). On macOS that's the Xcode command-line tools; on Windows, the MSVC build tools
and Strawberry Perl. No Docker.

```sh
cargo build --workspace
```

The first build compiles SQLCipher and OpenSSL from source: about six minutes on a 2015 Intel
MacBook Air, then cached. macOS binaries target macOS 12 (set in `.cargo/config.toml`).

After cloning, turn on the pre-commit secret check:

```sh
git config core.hooksPath .githooks
```

## Install the daemon on a Mac (macOS 12 or newer)

```sh
scripts/install-macos.sh
```

It builds `kudu` (release), wraps it in `~/Applications/Kudu Dev.app` (bundle id
`com.yourkudu.kudu.dev`, no Dock icon), signs it, and runs its `kudu install`: a LaunchAgent
(`~/Library/LaunchAgents/com.yourkudu.kudu.dev.plist`, `RunAtLoad` and `KeepAlive`) that starts
`kudu daemon` now and at every login. The data lives in
`~/Library/Application Support/Kudu Dev/` (private to you: the directory is 0700, the socket
and the database 0600), the key in your login Keychain (service `com.yourkudu.kudu.dev`), and
the daemon's log (operational messages only, never captured data) in
`~/Library/Logs/Kudu Dev/daemon.log`.

**If you installed the dev build before the rename**, `kudu install` moves it over first: it
stops the old login item, moves the old data folder to `Kudu Dev` and renames the database,
copies the key to the new Keychain item (macOS may ask you to allow that: it's in the
foreground), opens the store with the new key and checks it, and only then deletes the old
item and removes the old app. If any step fails before the old item is deleted, every step is
undone and the old install keeps working; if both data folders exist, it touches neither and
says so. `kudu status` names the old install while any of it is left. The steps and their
tests are in `crates/daemon/src/migrate.rs`.

Then **grant Accessibility** to Kudu Dev, so window titles and documents are recorded (without
it: apps, idle, lock and sleep only). On Monterey: System Preferences → Security & Privacy →
Privacy → Accessibility → click the lock → tick **Kudu Dev** (or + and add
`~/Applications/Kudu Dev.app`). `kudu status` says when it is granted (within 30 s, no restart).

Use the bundle's binary as `kudu`, so it shares the daemon's Keychain access. The path has a
space in it, so the alias quotes it inside its own quotes:

```sh
alias kudu='"$HOME/Applications/Kudu Dev.app/Contents/MacOS/kudu"'
kudu status          # the daemon, the store, Accessibility, what is recorded right now, disk use
kudu probe           # events as they are recorded (after the privacy rules); --all for every heartbeat
kudu metrics --day today
kudu timeline --day last  # the last day with activity (a day ends at 05:00 the next morning)
kudu tools                # today's time per known tool: AI chat, docs, mail, chat, design …
kudu contexts suggest     # proposed contexts (I5); `kudu contexts confirm ID --name … --mode job`
kudu classify --day today # each stretch's context and activity type, and where each came from
kudu label --day today    # label a day, one key a stretch; `kudu eval --days …` measures against it
kudu model                # the local model: status, download, on, off
kudu pause --minutes 30; kudu resume
kudu uninstall       # stops the daemon and removes the login item; `kudu wipe --yes` deletes the data
kudu brand           # every name this build leaves on the machine
```

While the daemon runs, every command goes through its socket; only the daemon opens the store.

**Every night while dogfooding**, from the repository:

```sh
scripts/dogfood-macos.sh            # appends today's section to docs/dogfood.md
scripts/dogfood-macos.sh --budget   # also the 10-minute budget run (10 more minutes)
```

It appends the status, the metrics, the last 40 lines of the timeline and the data folder's disk
use for the last day with activity (after midnight, that is still the evening just worked; pass
`YYYY-MM-DD` for another day). It only talks to the running daemon, so it never asks for the
Keychain. Add your notes under the section's "Notes".

**Signing.** The bundle is signed with your self-signed dev identity (named in
`crates/brand`; `kudu brand` prints it as `SIGNING_IDENTITY`) when you run the script from a
terminal, so the Accessibility grant survives rebuilds. `codesign` asks once, in a dialog, to
use that identity's private key: choose **Always Allow** (or allow it once and for all from a
terminal:
`security set-key-partition-list -S apple-tool:,apple:,codesign: -s -D "<the identity>" -t private ~/Library/Keychains/login.keychain-db`,
which asks for your login password). Unattended runs (no terminal) sign ad hoc, and an ad-hoc
build needs Accessibility granted again after each rebuild. Set `KUDU_SIGN=identity|adhoc` to
choose.

**The Keychain after a rebuild.** macOS ties a Keychain item to the exact build that may read it
(for code signed without an Apple Team ID, by its hash: the item's partition list holds one
`cdhash:` per approved build), so every rebuild must be approved once. `kudu install` (run by
the script) reads the key in the foreground, where macOS can ask you (enter your password,
**Always Allow**). "Allow" alone lets only that one command read it, not the daemon, so the
install then checks, with the installed binary and no dialog allowed, that the daemon will be
able to read it, and asks again if not. Only then does it stop the running daemon (which
flushes), wait for it to exit, and start the new one. It ends by saying plainly whether
recording works and whether Accessibility is granted. The daemon itself never shows a dialog:
if it can't read the key, it records nothing, `kudu status` says why, and running
`scripts/install-macos.sh` (or the bundle's `kudu install`) again fixes it.

Reinstalling over a running daemon is tested (it loads a LaunchAgent under a test label on a
scratch store, three times in a row, and removes it):

```sh
cargo test -p kudu-cli --test install -- --ignored
```

## The browser extension (Chrome, Edge, Brave, Arc)

Without it, a browser's time is recorded as "Google Chrome — page hidden": Kudu never reads a
browser's window title. The extension tells Kudu which tab is in front: its address and
title, never the page's content. A private window sends only "private", and a page on an
excluded domain (banks, health, your own) only "excluded". The core applies the same rules
again to whatever arrives. Everything is in [docs/BROWSER_EXTENSION.md](docs/BROWSER_EXTENSION.md).

1. `scripts/install-macos.sh` (or the bundle's `kudu install`) registers the native-messaging
   host with every installed Chromium browser and says which.
2. In the browser: `chrome://extensions` → **Developer mode** → **Load unpacked** →
   the repository's `extension` folder.
3. Switch tabs and check: `kudu status` shows a `browser extension:` line, and
   `kudu probe --all` shows `browser` lines.

Its permissions are `tabs` and `nativeMessaging`, nothing else. It is event-driven (no
polling): the daemon extends the last tab with its own tick while the browser is in front.

```sh
scripts/e2e-browser-macos.sh             # its tests: Chrome for Testing, headless, a temp profile
scripts/e2e-browser-macos.sh --budget 30 # 30 minutes with the extension, then 30 without
```

`kudu tools` lists the day's time per known tool from a registry shipped in the binary
(`crates/core/src/tools.json`: about 60 AI, docs, mail, chat, design and code tools by domain
and app id). A page's domain counts before its browser, so ChatGPT in Chrome is ChatGPT.

## On Windows (Windows 10 or 11, x64)

**Build.** Rust stable with the MSVC toolchain, the Visual Studio Build Tools (C++), and
Strawberry Perl for OpenSSL's build (set `OPENSSL_SRC_PERL` to its `perl.exe` if another Perl
comes first on the `PATH`, as Git Bash's does). No admin rights are needed for anything below.

```powershell
cargo build --workspace
cargo test --workspace
```

**Install the daemon** (per user, no admin, no dialog):

```powershell
cargo build --release -p kudu-cli
.\target\release\kudu.exe install
```

`kudu install` copies the binary to `%LOCALAPPDATA%\Programs\Kudu Dev\`, creates the database
key in Windows Credential Manager (a generic credential, target `com.yourkudu.kudu.dev:default`,
kept on this machine only), writes the login item (a value named `com.yourkudu.kudu.dev` under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) and starts it. The login item runs
`kudu daemon --supervise`: a small supervisor with no window that runs the daemon and starts it
again within a second or two if it dies (Windows' equivalent of launchd's `KeepAlive`). The data
lives in `%APPDATA%\Kudu Dev\` and the daemon's log (operational messages only) in
`%LOCALAPPDATA%\Kudu Dev\daemon.log`. The CLI talks to the daemon over a named pipe that only
your user (and SYSTEM) may open; the daemon checks every client's user and refuses any other.
There is no permission to grant on Windows: titles come from the window's caption, and Office's
document from Office itself.

```powershell
$k = "$env:LOCALAPPDATA\Programs\Kudu Dev\kudu.exe"
& $k status            # the daemon, the store, what is recorded right now
& $k probe             # events as they are recorded; --all for every heartbeat
& $k metrics --day today
& $k uninstall         # removes the login item, stops the daemon, removes the copy
& $k wipe --yes        # the data and the Credential Manager key
```

The same diagnostics without a daemon: `cargo run -p kudu-capture-windows --example state`
prints the lock state, whether a display request or a screen saver is active, and the seconds
since input.

**Unsigned dev builds.** On a PC with **Smart App Control** on, Windows blocks every unsigned
binary outright, with no way to allow it: the dev build runs only where it is off. Builds for
people get signed (Azure Trusted Signing or a certificate) before the alpha. Windows Defender
scans the new binary on first run; no exclusion is needed (or added: that needs admin).

**End-to-end tests** (on a real PC; they open and close their own windows):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\e2e-windows.ps1       # all, one at a time
powershell -ExecutionPolicy Bypass -File scripts\e2e-windows.ps1 e2e_4 # those matching
```

App switches through a Notepad stand-in, Explorer, Word and Edge; document state in Word, Excel
and PowerPoint through COM; a password manager's window and a browser page with planted titles
never landing; a planted file name landing redacted; lock and sleep injected into the daemon's
own window; `taskkill /F` under the supervisor; the real login item installed and removed; the
pipe's ACL and pause. The tests that drive the UI start only after 10 minutes without input
(set the product's `E2E_IDLE_S` to change that at your own desk) and only while no screen saver
has the screen, and stop if someone uses the PC. They never start Windows 11 Notepad (it
restores its last session's tabs, which may be someone else's), and they quit only the Office
instances they started, without saving.

**Budget** (installs the release build under a test label, measures it, uninstalls and wipes):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\budget-windows.ps1 -Minutes 60 -QuietMinutes 15
powershell -ExecutionPolicy Bypass -File scripts\other-apps-windows.ps1 -Minutes 5
```

On Windows the harness reports CPU (% of one core), the working set and private bytes, context
switches a second (the wakeup proxy: interrupt wakeups need admin rights to read), I/O writes
and SQLite pages. The daemon's targets are the same: under 0.5% of one core and 30 MB.

## Run the CLI on a fixture

The CLI keeps its key in the OS key store by default. For development, point it at a dev key
file instead, so nothing asks for keychain access:

```sh
export KUDU_DB=/tmp/kudu-dev/kudu.db
export KUDU_DEV_KEY_FILE=/tmp/kudu-dev/dev.key   # dev only: the key in a plain file

cargo run -p kudu-cli -- ingest --persona multi-hat     # a synthetic week into the store
cargo run -p kudu-cli -- metrics --week                 # every metric for that week
cargo run -p kudu-cli -- timeline --day 2026-10-07      # one day, segment by segment
cargo run -p kudu-cli -- delete --last-hour             # or --today, or --from/--to
cargo run -p kudu-cli -- export --out export.json
cargo run -p kudu-cli -- wipe --yes                     # database and key, gone
```

`cargo run -p kudu-cli -- --help` lists everything, including `fixture` (write a persona's
signals as JSON Lines), `key` (compare against the answer key), `pause` / `resume` and
`brand`.

## Test

```sh
cargo test --workspace
```

What the tests prove, and how each one is known to be able to fail, is in the session reports.
To re-prove the second part, break the design on purpose and watch the right tests fail:

```sh
python3 scripts/mutation-check.py         # deliberate breakages, each must be caught
scripts/test-secret-check.sh              # the pre-commit secret check refuses what it should
```

**Names live in one place.** `cargo test -p kudu-brand` scans the repository: no Rust string
literal outside `crates/brand`, and no line of a script, workflow or plist template, may spell
a name (use the `kudu_brand` constants; scripts `source scripts/brand.sh` and read the names
from the binary with `kudu brand --shell`), and nothing a person or a machine sees may use the
codename. [docs/BRAND.md](docs/BRAND.md) has the rules.

The one test that touches the real OS key store is ignored by default (a rebuilt, unsigned
binary can make macOS ask for keychain access):

```sh
cargo test -p kudu-core --test keychain -- --ignored
```

## End-to-end tests on a Mac

```sh
scripts/e2e-macos.sh
```

They run the real `kudu` against real apps: app switches (TextEdit, Finder, Preview, a
browser) landing within 2 s, TextEdit's document going untitled → edited → saved → edited →
closed, Preview opening a PDF, Keychain Access (excluded) leaving no trace, a page with a
planted title in a separate Chrome instance never landing, a planted file name landing
redacted, a lock injected through test-only notifications, `kill -9` under launchd, and the
socket's permissions and pause. They also run the in-process AppKit test, which drives real
NSDocument windows through the real watcher and Accessibility without any grant. They switch
apps and take the focus, so they refuse to start while someone is using the Mac, and leave
every app as they found it.

They never show a permission dialog: a test that needs one this Mac hasn't granted prints
`SKIPPED` with the reason. For the full run, grant the terminal you run them from
**Accessibility** (as above, for Terminal) and **Automation** of TextEdit and Preview, once:
`osascript -e 'tell application "TextEdit" to get name'` and the same with `"Preview"`, and
click OK.

Licences are enforced with [cargo-deny](https://github.com/EmbarkStudios/cargo-deny):

```sh
cargo deny check
```

## Budget harness

```sh
cargo run --release -p kudu-budget -- --duration 120
```

Two minutes of one window heartbeat a second, about ten app switches a minute and browser
events, written to an encrypted store and flushed every second. A parent process samples the
child from outside and reports CPU (average, p50, p95, max), memory (RSS p50, p95, max) and
disk writes. Targets for the core's share: under 0.5% CPU on average and under 40 MB. `--json
FILE` saves the numbers; CI prints them for each OS.

The running daemon, measured from outside:

```sh
target/release/kudu-budget --pid PID --duration 3600 --socket ~/Library/Application\ Support/Kudu\ Dev/kudu.sock
scripts/budget-macos.sh 60 15          # a 60-minute workload against the installed daemon
python3 scripts/other-apps-macos.py    # Chrome's and an Electron app's CPU, daemon on vs off
```

It reports CPU (average and p95, % of one core), memory (RSS and footprint), wakeups a second
(`proc_pid_rusage`: interrupt wakeups, and those that woke the idle package) and SQLite page
writes. The daemon's targets: under 0.5% of one core, under 30 MB and under 2 wakeups a second
(the public promise: 1% and 100 MB).

## CI

`.github/workflows/ci.yml` builds and tests on Windows and Linux on every push and pull request,
and on macOS Intel and Apple Silicon only on a push to `main` or a manual run (macOS minutes
cost ten times as much). It runs the budget harness on each, checks formatting, clippy (on
Linux, and on Windows for the Windows-only code), licences and secrets, and the Windows job
uploads a zipped dev build (`kudu.exe` and `scripts\install-windows.ps1`). Branches named
`win/*` (sessions on the Windows laptop, verified there) don't run CI at all. The live tests
(in-process AppKit, end-to-end) don't run in CI; they need a desktop session.
