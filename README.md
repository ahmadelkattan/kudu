# solo

A local agent that understands how one person works across every app on their laptop, and
keeps it on the laptop. `solo` is a codename.

This repository is the Rust workspace. Session I1 built the floor everything else stands on:
the event model, the encrypted store, the privacy rules, the metric queries, and the three
ways every later session is tested (synthetic persona weeks with answer keys, planted privacy
traps, and a resource-budget harness). **It captures nothing from the real OS yet**; the macOS
and Windows watchers arrive in I2 and I3.

| crate | what it is |
|---|---|
| `crates/capture` (`solo-capture`) | what watchers observe, and the `Watcher` trait I2/I3 implement |
| `crates/core` (`solo-core`) | heartbeat merge, encrypted store, privacy, pause/delete/export/wipe, metrics |
| `crates/fixtures` (`solo-fixtures`) | three synthetic persona weeks with independent answer keys and planted traps |
| `crates/budget` (`solo-budget`) | drives realistic load into the core and measures CPU, memory, disk writes |
| `crates/cli` (`solo`) | a dev CLI: ingest a fixture, timeline, metrics, delete, export, wipe |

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
python3 scripts/mutation-check.py         # 23 deliberate breakages, each must be caught
scripts/test-secret-check.sh              # the pre-commit secret check refuses what it should
```

The one test that touches the real OS key store is ignored by default (a rebuilt, unsigned
binary can make macOS ask for keychain access):

```sh
cargo test -p solo-core --test keychain -- --ignored
```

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

## CI

`.github/workflows/ci.yml` builds and tests on macOS Intel, macOS Apple Silicon, Windows and
Linux, runs the budget harness on each, and checks formatting, clippy, licences and secrets.
