# solo

A local agent that understands how one person works across every app on their laptop, and
keeps it on the laptop. `solo` is a codename.

This repository is the Rust workspace. Session I1 built the floor: the event model, the
encrypted store, the privacy rules, the metric queries, and the three ways every later session
is tested (synthetic persona weeks with answer keys, planted privacy traps, and a
resource-budget harness). Session I2 made it real on macOS: a daemon that records the
frontmost app, the focused window and its document, idle, lock and sleep, installed as a
login item, with a live probe. Windows capture arrives in I3, the browser extension in I4.

| crate | what it is |
|---|---|
| `crates/capture` (`solo-capture`) | what watchers observe, and the `Watcher` trait |
| `crates/capture-macos` (`solo-capture-macos`) | the macOS watcher: NSWorkspace, Accessibility (shallow, observers first), idle, lock, sleep, clock jumps |
| `crates/core` (`solo-core`) | heartbeat merge, encrypted store, privacy, pause/delete/export/wipe, metrics |
| `crates/daemon` (`solo-daemon`) | `solo daemon`: the recorder thread, the local socket, the login item |
| `crates/cli` (`solo`) | the one binary: `solo daemon` and every command |
| `crates/fixtures` (`solo-fixtures`) | three synthetic persona weeks with independent answer keys and planted traps |
| `crates/budget` (`solo-budget`) | measures CPU, memory, wakeups and writes: of the core under load, or of a running daemon (`--pid`) |
| `crates/testkit` (`solo-testkit`) | test-only: an independent SQLCipher page decryptor and byte scans |
| `crates/e2e` (`solo-e2e`) | planted end-to-end tests on real apps (all ignored; `scripts/e2e-macos.sh`) |

The macOS signals and which app gives which are in [docs/MACOS_SIGNALS.md](docs/MACOS_SIGNALS.md).

The contract is in [docs/EVENTS.md](docs/EVENTS.md) and every metric's definition in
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

It builds `solo` (release), wraps it in `~/Applications/Solo Dev.app` (bundle id
`app.solo.dev`, no Dock icon), signs it, and runs its `solo install`: a LaunchAgent
(`~/Library/LaunchAgents/app.solo.dev.plist`, `RunAtLoad` and `KeepAlive`) that starts
`solo daemon` now and at every login. The data lives in `~/Library/Application Support/solo/`
(private to you: the directory is 0700, the socket and the database 0600), the key in your
login Keychain, and the daemon's log (operational messages only, never captured data) in
`~/Library/Logs/solo/daemon.log`.

Then **grant Accessibility** to Solo Dev, so window titles and documents are recorded (without
it: apps, idle, lock and sleep only). On Monterey: System Preferences → Security & Privacy →
Privacy → Accessibility → click the lock → tick **Solo Dev** (or + and add
`~/Applications/Solo Dev.app`). `solo status` says when it is granted (within 30 s, no restart).

Use the bundle's binary as `solo`, so it shares the daemon's Keychain access:

```sh
alias solo="$HOME/Applications/Solo Dev.app/Contents/MacOS/solo"
solo status          # the daemon, the store, Accessibility, what is recorded right now
solo probe           # events as they are recorded (after the privacy rules); --all for every heartbeat
solo metrics --day today
solo timeline --day today
solo pause --minutes 30; solo resume
solo uninstall       # stops the daemon and removes the login item; `solo wipe --yes` deletes the data
```

While the daemon runs, every command goes through its socket; only the daemon opens the store.

**Signing.** The bundle is signed with the self-signed identity `solo dev` from your login
Keychain when you run the script from a terminal, so the Accessibility grant survives rebuilds.
`codesign` asks once, in a dialog, to use that identity's private key: choose **Always Allow**
(or allow it once and for all from a terminal:
`security set-key-partition-list -S apple-tool:,apple:,codesign: -s -D "solo dev" -t private ~/Library/Keychains/login.keychain-db`,
which asks for your login password). Unattended runs (no terminal) sign ad hoc, and an ad-hoc
build needs Accessibility granted again after each rebuild. Set `SOLO_SIGN=identity|adhoc` to
choose.

**The Keychain after a rebuild.** macOS ties a Keychain item to the exact build that may read it
(for code signed without an Apple Team ID, by its hash), so every rebuild must be approved once.
`solo install` (run by the script) reads the key in the foreground, where macOS can ask you
(enter your password, **Always Allow**), then restarts the daemon, which reads it without a
dialog. The daemon itself never shows one: if it can't read the key, it records nothing,
`solo status` says why, and running `scripts/install-macos.sh` (or the bundle's
`solo install`) again fixes it.

## Run the CLI on a fixture

The CLI keeps its key in the OS key store by default. For development, point it at a dev key
file instead, so nothing asks for keychain access:

```sh
export SOLO_DB=/tmp/solo-dev/solo.db
export SOLO_DEV_KEY_FILE=/tmp/solo-dev/dev.key   # dev only: the key in a plain file

cargo run -p solo-cli -- ingest --persona multi-hat     # a synthetic week into the store
cargo run -p solo-cli -- metrics --week                 # every metric for that week
cargo run -p solo-cli -- timeline --day 2026-10-07      # one day, segment by segment
cargo run -p solo-cli -- delete --last-hour             # or --today, or --from/--to
cargo run -p solo-cli -- export --out export.json
cargo run -p solo-cli -- wipe --yes                     # database and key, gone
```

`cargo run -p solo-cli -- --help` lists everything, including `fixture` (write a persona's
signals as JSON Lines), `key` (compare against the answer key) and `pause` / `resume`.

## Test

```sh
cargo test --workspace
```

What the tests prove, and how each one is known to be able to fail, is in the session report.
To re-prove the second part, break the design on purpose and watch the right tests fail:

```sh
python3 scripts/mutation-check.py         # 42 deliberate breakages, each must be caught
scripts/test-secret-check.sh              # the pre-commit secret check refuses what it should
```

The one test that touches the real OS key store is ignored by default (a rebuilt, unsigned
binary can make macOS ask for keychain access):

```sh
cargo test -p solo-core --test keychain -- --ignored
```

## End-to-end tests on a Mac

```sh
scripts/e2e-macos.sh
```

They run the real `solo` against real apps: app switches (TextEdit, Finder, Preview, a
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
cargo run --release -p solo-budget -- --duration 120
```

Two minutes of one window heartbeat a second, about ten app switches a minute and browser
events, written to an encrypted store and flushed every second. A parent process samples the
child from outside and reports CPU (average, p50, p95, max), memory (RSS p50, p95, max) and
disk writes. Targets for the core's share: under 0.5% CPU on average and under 40 MB. `--json
FILE` saves the numbers; CI prints them for each OS.

The running daemon, measured from outside:

```sh
target/release/solo-budget --pid PID --duration 3600 --socket ~/Library/Application\ Support/solo/solo.sock
scripts/budget-macos.sh 60 15          # a 60-minute workload against the installed daemon
python3 scripts/other-apps-macos.py    # Chrome's and an Electron app's CPU, daemon on vs off
```

It reports CPU (average and p95, % of one core), memory (RSS and footprint), wakeups a second
(`proc_pid_rusage`: interrupt wakeups, and those that woke the idle package) and SQLite page
writes. The daemon's targets: under 0.5% of one core, under 30 MB and under 2 wakeups a second
(the public promise: 1% and 100 MB).

## CI

`.github/workflows/ci.yml` builds and tests on macOS Intel, macOS Apple Silicon, Windows and
Linux, runs the budget harness on each, and checks formatting, clippy, licences and secrets.
The live macOS tests (in-process AppKit, end-to-end) don't run in CI; they need a desktop
session and are run with `scripts/e2e-macos.sh`.
