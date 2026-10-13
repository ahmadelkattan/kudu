# Session I1: foundations

13 October 2026, run unattended on the old MacBook. Builds the floor: event model, encrypted
store, privacy rules, metric queries, plus the three ways every later session is tested
(synthetic persona weeks with answer keys, planted privacy traps, the budget harness).
**Captures nothing from the real OS**: that is I2 and I3.

**Headline.** Every local test passes. Each persona week replays through the real recorder
into an encrypted store and reproduces its answer key exactly, field by field. Planted secrets
never reach the database, its free space, the WAL, the raw bytes or an export. The file is
unreadable without the key. A writer killed 100 times mid-batch never lost an acknowledged
batch or left a partial one. 23 deliberate breakages of the design are each caught by the
tests (`scripts/mutation-check.py`). Under realistic load the core used 0.052% of one core
and 4.9 MB of memory on this Mac, against targets of 0.5% and 40 MB. **CI is written but
unverified**: it runs when you push.

## Machine and toolchain

| | |
|---|---|
| Mac | MacBook Air, **Intel** Core i5-5350U (Broadwell, 2 cores / 4 threads, 1.8 GHz), 8 GB, macOS 12.7.6 (21H1320) |
| Rust | **1.98.1 stable**, from Homebrew. It was already installed, so I did **not** install rustup. `rust-version` is 1.89 (a test-only dependency needs it). |
| Tests | `cargo test` (not nextest): **88 tests pass** across the five crates (`cargo test --workspace`, 2 m 18 s on this Mac including compilation), plus 1 ignored real-keychain test, run separately |
| Other tools | `cargo-deny` 0.20.2, installed as the prebuilt release binary (checksum verified) into `~/.cargo/bin` |
| SQLCipher | **4.14.0 community** (SQLite 3.51.3), compiled from source by `libsqlite3-sys` 0.38.2 through `rusqlite` 0.40.2, feature `bundled-sqlcipher-vendored-openssl` |
| OpenSSL | **3.6.3**, compiled from source by `openssl-src` 300.6.1 and linked statically |
| Build time here | first debug build 5 m 46 s, first release build 7 m 12 s (almost all of it OpenSSL), then incremental |
| macOS target | 12.0, set in `.cargo/config.toml` and CI, so binaries built on newer macOS still run on Monterey |

### The SQLCipher build choice: bundled, with vendored OpenSSL, on every OS

- **One crypto provider everywhere.** Mac, Windows and Linux run the same AES-256-CBC +
  HMAC-SHA512 code, so the CI matrix tests what ships and the file format is identical
  across OSes. That matters for Mac↔Windows sync later.
- **No runtime dependency.** The system-library option needs SQLCipher installed on the user's
  machine, which isn't there. Windows has no system OpenSSL at all. The non-vendored bundled
  build on macOS would quietly link a Homebrew `libcrypto` if one is found, and users won't
  have it.
- **Cost:** about six minutes of first build on this Mac (cached after), about 2–3 MB of binary,
  and we own OpenSSL updates (`cargo update -p openssl-src`).
- **Alternative kept open:** on macOS, `bundled-sqlcipher` without vendoring uses Apple's
  CommonCrypto. That gives a smaller binary and OS-patched crypto, at the price of two crypto
  providers to test. Worth revisiting before signing and notarisation if binary size matters.

## What is proven (run locally on this Mac)

"Caught" means: `scripts/mutation-check.py` broke that part of the design on purpose, and the
named tests failed. All 23 mutations are caught (final full run on this Mac: 23/23 caught, about 4 minutes). Three
needed stronger tests or fixtures before they were caught; that history is under **What
mutation testing found**.

| # | test | what it checks | result | how we know it can fail |
|---|---|---|---|---|
| 1 | **Heartbeat merge**: `core/src/heartbeat.rs` (12 unit tests), `tests/store.rs::the_writer_stores_exactly_what_the_heartbeat_rules_say` | identical data within the 5 s pulse extends; changed data closes at the change instant; a gap closes without bridging; forward jumps are gaps; backward jumps close, restart and leave one marker; late duplicates within 1 s don't count as jumps; sleep and lock close events and drop heartbeats; unmatched transitions are ignored; events over an hour are cut; failed flushes keep everything queued. Through the store: exact rows after a flush every second, and nothing at all stored inside a lock | pass | caught: bridging gaps; merging changed data; no backward-jump detection; recording while locked |
| 2 | **Replay to the key**: `core/tests/replay.rs` (3 personas) | each persona week (0.55–1.04 M signals) goes through the recorder into an encrypted store, flushed every 60 signals. Metrics match the key on **every** field: active, excluded, idle, locked, asleep, per app/doc/domain, switches, switches by hour, the 7×24 heatmap, per-day totals, after-hours, every focus block, the longest block. Each day queried on its own range matches too | pass | caught: browser time counted while the browser is behind; overlaps after a backward jump counted twice; idle counted as active; switches across idle; weekends counted as working time. It also caught **two real fixture bugs** (below), i.e. it fails when the key side is wrong too |
| 3 | **Planted secrets never land**: `core/tests/privacy.rs`, plus every persona in `replay.rs` | traps: a password manager's title, a private window (window and tab), banking, health and user-added domains, an email and a card number in titles, a token in a URL query, sensitive document paths. Scanned in every stored string, the JSON export, every decrypted page *including free space*, the decrypted WAL, and the raw bytes of the db/-wal/-shm. No stored event names an excluded app. Excluded time is counted exactly (5 × 60 s here; 95–170 s per persona week), with no detail. Positive controls: the redacted forms (`Inbox - [email] - Gmail`, `Statement_[number].pdf`, …) **are** stored, and the scans can see them | pass | caught: excluded apps recorded; private windows recorded; excluded domains recorded; no redaction; query strings kept |
| 4 | **Encryption at rest**: `tests/store.rs::the_file_is_encrypted_at_rest` | an independent page decryptor in the tests (AES-256-CBC, raw key, IV in the page reserve) finds the planted title, which proves the scans can see. Then: no title, app id or `SQLite format 3` in the raw bytes; under 1% zero bytes (a plain SQLite file is mostly zeros); SQLite without the key gets `NotADatabase`; the system `sqlite3` fails too; a wrong key is `WrongKey`; the right key reads it back and passes `PRAGMA cipher_integrity_check` | pass | caught: no `PRAGMA key` |
| 5 | **Delete is real**: `tests/store.rs::delete_last_hour_is_gone_from_queries_and_from_the_file`, `…delete_trims_and_splits…` | before: every secret is in the decrypted file. After "delete last hour": gone from range queries, metrics (0 active), export, decrypted pages, the WAL and the raw bytes. Earlier data intact; recording continues. Straddling events are trimmed, or split in two | pass | caught: `secure_delete` off (secrets stay in freed cells); no WAL checkpoint after delete (secrets stay in old WAL frames) |
| 6 | **Wipe**: `tests/store.rs::wipe_removes…`, `…a_database_without_its_key…` | db, -wal, -shm and key gone; a fresh start makes a new key (different) and an empty store. A file whose key is missing is refused, not overwritten with a new key, and can still be wiped | pass | caught: wipe keeps the key |
| 7 | **Crash safety**: `core/tests/crash.rs` | the test binary re-runs itself as a child writer, killed (SIGKILL / TerminateProcess) 100 times on the same file. Each time: reopens, passes `quick_check` and `cipher_integrity_check`, and holds **exactly** the state of the last acknowledged batch or of the batch in flight (computed independently with the pure engine). Earlier iterations re-verified at the end. Last run: 100 kills, 3,951 acknowledged batches, 8 in-flight batches landed after their ACK, 28,370 events intact | pass | caught: a transaction per row instead of per batch (a kill leaves a partial batch) |
| 8 | **Budget smoke**: `solo-budget` | 2 minutes: a window heartbeat a second, about 10 app switches a minute, browser events, a flush a second, encrypted store. A parent samples the child from outside | **pass**: 0.052% CPU, 4.9 MB max (details below) | exits non-zero when average CPU ≥ 0.5% of a core or max RSS ≥ 40 MB; both are measured from the OS, not estimated |
| — | **Real OS key store**: `core/tests/keychain.rs` (`#[ignore]`) | creates a key in the login Keychain under a unique account, opens a store with it, wipes both | **pass**, run once on this Mac behind a 120-second kill timer: 0.62 s, **no access prompt**; `security find-generic-password -s solo` afterwards finds nothing | it fails if the key isn't kept, read back or deleted |
| 9 | **Cross-OS** | `.github/workflows/ci.yml` runs build, all tests, the real key-store test, the budget harness, the macOS-12 minimum-version check, fmt, clippy, cargo-deny and the secret scan | **unverified** (runs when you push) | — |

Also tested: migrations are versioned, run once, roll back when one fails, and an old build
refuses a newer schema (caught: migration outside a transaction). Pause records nothing,
survives a restart, and a timed pause ends by itself (caught: pause still records). Retention
deletes everything older than N days, from the file too (caught: wrong cutoff). Export holds
every event and setting. The URL, redaction, exclusion-rule, time-zone and civil-date code has
its own unit tests. The pre-commit secret check has a test of its own
(`scripts/test-secret-check.sh`, 14 cases). Fixtures: 23 tests, including determinism,
committed keys, coverage of every scenario, signal sanity, and three scenarios checked by hand.

### What mutation testing found

The first runs caught 20 of 23. The three misses were weak tests, not a broken design.

- **Excluded apps in the `app` bucket.** With app-bucket exclusion switched off, the window was
  still excluded, so no metric moved and no planted title leaked. But "1Password was frontmost
  at 10:02" would have been stored. Now no stored event may name an excluded app, and the
  password manager's id is a planted string.
- **Recording while locked.** The test only looked at app events, so excluded placeholders
  stored during a lock passed. The recorder now skips the engine entirely while locked, and the
  test asserts nothing at all is stored inside a lock. The engine keeps its own guard as well,
  so the mutation has to switch off both (defence in depth).
- **Overlaps after a backward clock jump.** The fixture's jump had the same content on both
  sides, so "earlier recording wins" made no difference. The jump now crosses a content change,
  and the mutation is caught.
- **The replay itself found two fixture bugs** on its first run. The week's opening `Sleep`
  was never emitted, so the core saw a lone `Wake` and correctly ignored it. And one
  hand-written expectation kept an unredacted path; the core had correctly redacted it.

## What is assumed, not yet proven

**Real OS events (I2, I3) may differ from the fixtures:**
- **Heartbeat cadence and jitter.** Fixtures beat exactly once a second on whole seconds. Real
  watchers drift, skip seconds under App Nap or load, and report app and window from different
  callbacks. The pulse is 5 s and jitter 1 s; both are assumptions until a real day is replayed.
- **Lock and sleep signals arrive in order and on time.** The core drops heartbeats while
  locked, so a missed `Unlock` would stop recording until the next one. The daemon must report
  the current lock state when it starts.
- **Browser URLs.** Exclusion by domain needs a URL. A browser window whose URL the watcher
  can't read (no extension, no AppleScript access) would store a bank page's *title*. I2 must
  read URLs for Chrome-family browsers and Safari, and detect private windows, or treat such
  titles as excluded.
- **The `app` bucket during a private window.** It records "Chrome was frontmost". The window
  and tab are excluded, and metrics count that time as excluded, but the app row exists.
- **Idle semantics.** Fixtures model idle as a clean interval. Real idle detection back-dates
  idle to the last input after a timeout; I2 decides the timeout.
- **Time zone.** Metrics take a zone provider; fixtures use fixed offsets. DST changes inside a
  range are handled in code but untested. Travel isn't modelled.
- **Throughput beyond fixtures.** The heaviest real day (dozens of windows a minute) hasn't
  been measured. The budget harness runs about 10 switches a minute.
- **The fixtures are coarser than real days.** The multi-hat week is the rich one: 280
  switches, seeded variation, interruptions at exactly 119 s and 120 s. The freelancer (55
  switches, one 7-hour Notion block) and employee (49 switches) weeks cover every scenario
  but switch far less than people do. The `untitled` flag is never set (an untitled
  document has no path). Browser windows report a generic title and leave the URL to the
  extension, except for one Notion page and the banking trap.

**CI must still confirm:**
- That it builds at all on Windows: vendored OpenSSL needs Perl and the MSVC tools. GitHub's
  image has Strawberry Perl, but this is the most likely first failure.
- That the runner labels exist. `macos-13` was retired by GitHub in December 2025, so I used
  `macos-15-intel` for Intel and `macos-15` for Apple Silicon (see Decisions).
- The real key-store test on macOS and Windows runners (it is `continue-on-error`).
- The budget numbers per OS (noisy shared VMs: recorded, not enforced).
- Every test on Windows and Linux. File locking, path separators and process kill differ; the
  crash test re-executes the test binary and kills it with `TerminateProcess` there.
- `cargo deny check` in CI, and the `minos 12.0` check on both Mac images.

**Not measured:** energy (`powermetrics` needs root); sustained 8-hour runs (the harness takes
`--duration`); memory after weeks of uptime.

## Decisions I made

1. **Kept the installed Rust** (Homebrew 1.98.1) instead of installing rustup: the prompt says
   to install only if missing. Homebrew's Rust can't add targets; nothing in I1 needs one.
2. **SQLCipher bundled with vendored OpenSSL** on every OS (above).
3. **A raw 256-bit key, no KDF.** The key is random, so PBKDF2's 256,000 rounds add nothing
   and would cost a few hundred ms at every open.
4. **`keyring-core` with the native stores directly**, not `keyring` v4's all-in-one. That one
   pulls in zbus and async on Linux. Linux gets no OS key store (it runs CI only); the
   key-store provider says so.
5. **The observation types live in `solo-capture`; `solo-core` depends on it.** The fixtures
   crate then builds on `solo-capture` alone, so the answer keys structurally *cannot* call the
   core's metric code. I2 and I3 should put OS code in separate crates (`capture-macos`,
   `capture-windows`) so the core never pulls in `objc2` or `windows`.
6. **Changed data closes the previous event at the instant of the change** (ActivityWatch
   leaves up to a poll interval unaccounted). Pulse 5 s, jitter 1 s.
7. **Nothing is recorded while the screen is locked or the machine asleep**, not even the
   frontmost app the watcher keeps reporting.
8. **Backward clock jumps:** close, restart and leave a marker; overlapping time is resolved
   at query time, with the earlier recording winning. No instant is ever counted twice; up to
   the size of the jump is lost. **Forward jumps** are treated as gaps.
9. **No stored event lasts over an hour**; longer ones are cut into contiguous pieces, and the
   schema enforces it with a CHECK. That lets the only index be `(bucket_id, start_ms)`, so
   extending an open event (every second) rewrites the row but no index page, and range
   queries stay bounded.
10. **Excluded events keep nothing**, not even a reason: "health" or "private" would itself say
    something.
11. **URLs lose their query, fragment and user-info.** They often carry tokens and passwords.
    This costs identity on sites that put it in the query (YouTube's `?v=`); I5 can allow
    specific parameters per domain.
12. **Redaction rule:** emails become `[email]`; digit runs of 9 or more (single spaces or
    hyphens allowed between digits) become `[number]`. Dates (8 digits) survive; long
    timestamps and phone numbers are masked, which is the safe direction.
13. **Active time includes excluded time.** You were at the machine; per-app totals then sum to
    active minus excluded.
14. **Switches** count only between contiguous active stretches. Coming back from idle to a
    different app is not a switch. Excluded time has one shared identity.
15. **Focus is per document**: interruptions strictly under 120 s are absorbed, locks and sleep
    always end a block, blocks of 10 minutes or more are listed, and the longest is over all
    blocks. Per-context focus waits for I5.
16. **Metrics are per host.** Two machines used at once would otherwise double count.
17. **`synchronous = NORMAL`** in WAL mode: a process crash loses nothing committed; power loss
    can lose the last commits but never corrupts. **`temp_store = MEMORY`**, so no plaintext
    temp files. **`cipher_memory_security` stays off** (SQLCipher's default): it zeroes every
    freed allocation and locks pages, which costs CPU forever, against an attacker who already
    has root (and therefore the keychain).
18. **Pause records nothing, not even a marker**, and survives a restart. Lock and sleep state
    is still tracked while paused, so resuming is correct.
19. **Wipe deletes the key first**, then the files. Once the key is gone, any remnant on disk is
    noise (crypto-shredding). A file whose key is missing is refused rather than overwritten.
20. **The CLI uses the OS key store by default**, plus a clearly labelled dev key file
    (`SOLO_DEV_KEY_FILE`) for development and CI. Tests use an in-memory provider; nothing in
    the test suite can show a dialog.
21. **The crash test re-executes its own test binary as the child**, so it needs no extra
    binary in the shipped crates.
22. **A test-only SQLCipher page decryptor** (the `aes` crate, dev-dependency only). It is the
    only way to prove deleted and planted strings aren't in *free space*. Encryption makes the
    raw-bytes check trivially true, so the decrypted scan is the meaningful one.
23. **The answer key is computed one cell per wall second.** The subagent first wrote it as an
    interval sweep, which is the same method family as the core's segment builder; I rewrote
    it to per-second cells so a shared boundary bug can't hide. All fixture boundaries are
    whole seconds.
24. **CI runners:** `macos-15-intel` (Intel) and `macos-15` (Apple Silicon), because
    `macos-13` was retired. The budget step reports per OS without failing the job: shared
    VMs are noisy, and the binding numbers come from real laptops.
25. **Licence exception:** `unicode-ident` is `(MIT OR Apache-2.0) AND Unicode-3.0`. It is
    compile-time only (inside proc-macros like `serde_derive`), never linked into a binary, and
    Unicode-3.0 is permissive and OSI-approved. `deny.toml` allows it for that one crate only;
    everything else must be MIT, Apache-2.0 (also with the LLVM exception), BSD-2/3, ISC,
    Zlib, MPL-2.0 or MIT-0.
26. **The pre-commit hook** is `.githooks/pre-commit`, enabled with
    `git config core.hooksPath .githooks` (done in this clone; the README says so for new
    clones). CI runs the same scan over every tracked file. It refused this session's first
    commit, because `Cargo.lock` checksums look like hex keys; lockfiles are now skipped.
27. **Budget CPU is reported as % of one core** (Activity Monitor's convention, stricter than %
    of the machine), from the OS's total CPU time. Percentiles use 5-second windows, because
    the OS reports CPU time in whole milliseconds. Disk writes are measured as SQLite's own
    page writes; the OS's per-process physical-write counter read 0 KB in both runs, so it
    can't measure this.
28. **Subagents**: two `mechanic-sonnet` runs, one for the fixtures generator and one for the
    CLI. I wrote the event model, metrics, store, privacy, budget harness, tests and specs. I
    reviewed both diffs, ran their checks myself, and fixed what I found: the per-second key,
    the opening `Sleep`, a wrong expectation, too little variation and switching in the
    multi-hat week, and a backward jump that couldn't test its rule.

## Budget numbers (this Mac)

Release build, `solo-budget --duration 120`, nothing else running. Chip: **Intel Core
i5-5350U** (2015 MacBook Air, the worst-case machine). Measured from a parent process from
outside the child that runs the core, after a 3-second warm-up.

| | flush every 1 s (as specified) | flush every 5 s (for comparison) |
|---|---|---|
| load | 426 heartbeats in 124 s (a window heartbeat a second, plus app, afk and 54 browser beats), 29 app switches (14 a minute; the seeded walk ran a little above 10) | same load |
| **CPU, average** | **0.052% of one core** (0.013% of the machine) | 0.018% of one core |
| CPU, per 5 s window | p50 0.060%, p95 0.080%, max 0.080% | p50 0.020%, p95 0.020%, max 0.020% |
| **memory (RSS)** | **p50 4.9 MB, p95 4.9 MB, max 4.9 MB** | max 4.9 MB |
| work per second, inside the child | p50 462 µs, p95 793 µs, max 1,169 µs | p50 40 µs (no flush), p95 780 µs |
| writes | 331 pages to the WAL: 644 KB a minute (about 0.9 GB a day if it ran 24 h) | 79 pages: 154 KB a minute |
| startup | 13 ms CPU to start and open the store | 12 ms |
| store at the end | 56 KB on disk | 56 KB |

**Verdict: PASS**, about 10× under the CPU target (0.5%) and 8× under the memory target
(40 MB). The core is not the part of the budget to worry about; OS capture (I2) and the
dashboard (I6) will be.

Notes:
- CPU is total user+system time from the OS divided by wall time, as % of one core (Activity
  Monitor's convention). The OS reports CPU time in whole milliseconds, so percentiles use
  5-second windows; at 0.05% a single second is below the counter's resolution.
- Most of the per-second work is the commit: SQLCipher encrypts and authenticates each page
  written. Flushing every 5 s writes the same rows once instead of five times, which is
  where the 3× CPU and 4× write savings come from. Up to 5 s could be lost on a crash. That
  trade-off is I2's call.
- The write volume is logical (SQLite's own page-write counter). The WAL is reused after each
  checkpoint and the OS coalesces writes in its page cache: the per-process physical-write
  counter showed 0 KB over each 2-minute run. On SSDs it is negligible wear either way; it
  matters for energy, which needs `powermetrics` (root) in I2's 8-hour run.
- CI will print the same report for macOS Intel, macOS Apple Silicon, Windows and Linux, and
  attach `budget.json` per OS. Not seen yet.

## Dependencies and licences

**117 third-party crates** in the resolved graph for all four targets, 13 of them test-only. All
pass `cargo deny check` with the policy in `deny.toml`. Every licence expression offers MIT,
Apache-2.0 or Zlib; the one with an extra term is `unicode-ident` (Unicode-3.0, compile-time
only; see Decisions). Counts: MIT OR Apache-2.0 in its various spellings 98; MIT 9; Unlicense
OR MIT 3 (taken as MIT); Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT 2; Zlib OR
Apache-2.0 OR MIT 2; Zlib 1 (`foldhash`); MIT OR Apache-2.0 OR LGPL-2.1-or-later 1 (`r-efi`,
taken as MIT); (MIT OR Apache-2.0) AND Unicode-3.0 1.

Direct dependencies: `rusqlite` (MIT), `libsqlite3-sys` (MIT), `openssl-src` (MIT/Apache-2.0),
`openssl-sys` (MIT), `keyring-core`, `apple-native-keyring-store`, `windows-native-keyring-store`
(MIT OR Apache-2.0), `getrandom`, `zeroize`, `serde`, `serde_json`, `thiserror` (MIT OR
Apache-2.0), `sysinfo` (MIT), `clap`, `chrono` (MIT OR Apache-2.0); test-only `tempfile` and
`aes` (MIT OR Apache-2.0).

<details><summary>Every crate and its licence</summary>

| crate | version | licence | |
|---|---|---|---|
| aes | 0.9.3 | MIT OR Apache-2.0 | test only |
| aho-corasick | 1.1.5 | Unlicense OR MIT |  |
| android_system_properties | 0.1.6 | MIT OR Apache-2.0 |  |
| anstream | 1.0.0 | MIT OR Apache-2.0 |  |
| anstyle | 1.0.14 | MIT OR Apache-2.0 |  |
| anstyle-parse | 1.0.0 | MIT OR Apache-2.0 |  |
| anstyle-query | 1.1.5 | MIT OR Apache-2.0 |  |
| anstyle-wincon | 3.0.11 | MIT OR Apache-2.0 |  |
| apple-native-keyring-store | 1.0.2 | MIT OR Apache-2.0 |  |
| autocfg | 1.5.1 | Apache-2.0 OR MIT |  |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |  |
| bumpalo | 3.20.3 | MIT OR Apache-2.0 |  |
| byteorder | 1.5.0 | Unlicense OR MIT |  |
| cc | 1.8.0 | MIT OR Apache-2.0 |  |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |  |
| chrono | 0.4.45 | MIT OR Apache-2.0 |  |
| cipher | 0.5.2 | MIT OR Apache-2.0 | test only |
| clap | 4.6.7 | MIT OR Apache-2.0 |  |
| clap_builder | 4.6.7 | MIT OR Apache-2.0 |  |
| clap_derive | 4.6.7 | MIT OR Apache-2.0 |  |
| clap_lex | 1.1.1 | MIT OR Apache-2.0 |  |
| colorchoice | 1.0.5 | MIT OR Apache-2.0 |  |
| core-foundation | 0.10.1 | MIT OR Apache-2.0 |  |
| core-foundation-sys | 0.8.7 | MIT OR Apache-2.0 |  |
| cpubits | 0.1.1 | MIT OR Apache-2.0 | test only |
| cpufeatures | 0.3.1 | MIT OR Apache-2.0 | test only |
| crypto-common | 0.2.2 | MIT OR Apache-2.0 | test only |
| errno | 0.3.14 | MIT OR Apache-2.0 | test only |
| fallible-iterator | 0.3.0 | MIT/Apache-2.0 |  |
| fallible-streaming-iterator | 0.1.9 | MIT/Apache-2.0 |  |
| fastrand | 2.5.0 | Apache-2.0 OR MIT | test only |
| find-msvc-tools | 0.1.14 | MIT OR Apache-2.0 |  |
| foldhash | 0.2.0 | Zlib |  |
| futures-core | 0.3.34 | MIT OR Apache-2.0 |  |
| futures-task | 0.3.34 | MIT OR Apache-2.0 |  |
| futures-util | 0.3.34 | MIT OR Apache-2.0 |  |
| getrandom | 0.4.3 | MIT OR Apache-2.0 |  |
| hashbrown | 0.16.1 | MIT OR Apache-2.0 |  |
| hashbrown | 0.17.1 | MIT OR Apache-2.0 |  |
| hashlink | 0.12.2 | MIT OR Apache-2.0 |  |
| heck | 0.5.0 | MIT OR Apache-2.0 |  |
| hybrid-array | 0.4.15 | MIT OR Apache-2.0 | test only |
| iana-time-zone | 0.1.65 | MIT OR Apache-2.0 |  |
| iana-time-zone-haiku | 0.1.2 | MIT OR Apache-2.0 |  |
| inout | 0.2.2 | MIT OR Apache-2.0 | test only |
| is_terminal_polyfill | 1.70.2 | MIT OR Apache-2.0 |  |
| itoa | 1.0.18 | MIT OR Apache-2.0 |  |
| js-sys | 0.3.106 | MIT OR Apache-2.0 |  |
| keyring-core | 1.0.1 | MIT OR Apache-2.0 |  |
| libc | 0.2.190 | MIT OR Apache-2.0 |  |
| libsqlite3-sys | 0.38.2 | MIT |  |
| linux-raw-sys | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | test only |
| log | 0.4.34 | MIT OR Apache-2.0 |  |
| memchr | 2.8.3 | Unlicense OR MIT |  |
| ntapi | 0.4.3 | Apache-2.0 OR MIT |  |
| num-traits | 0.2.19 | MIT OR Apache-2.0 |  |
| objc2-core-foundation | 0.3.2 | Zlib OR Apache-2.0 OR MIT |  |
| objc2-io-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT |  |
| once_cell | 1.21.4 | MIT OR Apache-2.0 |  |
| once_cell_polyfill | 1.70.2 | MIT OR Apache-2.0 |  |
| openssl-src | 300.6.1+3.6.3 | MIT/Apache-2.0 |  |
| openssl-sys | 0.9.117 | MIT |  |
| pin-project-lite | 0.2.17 | Apache-2.0 OR MIT |  |
| pkg-config | 0.3.34 | MIT OR Apache-2.0 |  |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |  |
| quote | 1.0.47 | MIT OR Apache-2.0 |  |
| r-efi | 6.0.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |  |
| regex | 1.13.1 | MIT OR Apache-2.0 |  |
| regex-automata | 0.4.18 | MIT OR Apache-2.0 |  |
| regex-syntax | 0.8.11 | MIT OR Apache-2.0 |  |
| rsqlite-vfs | 0.1.1 | MIT |  |
| rusqlite | 0.40.2 | MIT |  |
| rustix | 1.1.5 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | test only |
| rustversion | 1.0.23 | MIT OR Apache-2.0 |  |
| security-framework | 3.7.0 | MIT OR Apache-2.0 |  |
| security-framework-sys | 2.17.0 | MIT OR Apache-2.0 |  |
| serde | 1.0.229 | MIT OR Apache-2.0 |  |
| serde_core | 1.0.229 | MIT OR Apache-2.0 |  |
| serde_derive | 1.0.229 | MIT OR Apache-2.0 |  |
| serde_json | 1.0.154 | MIT OR Apache-2.0 |  |
| shlex | 2.0.1 | MIT OR Apache-2.0 |  |
| slab | 0.4.12 | MIT |  |
| smallvec | 1.16.3 | MIT OR Apache-2.0 |  |
| sqlite-wasm-rs | 0.5.5 | MIT |  |
| strsim | 0.11.1 | MIT |  |
| syn | 2.0.119 | MIT OR Apache-2.0 |  |
| syn | 3.0.9 | MIT OR Apache-2.0 |  |
| sysinfo | 0.39.6 | MIT |  |
| tempfile | 3.27.0 | MIT OR Apache-2.0 | test only |
| thiserror | 2.0.21 | MIT OR Apache-2.0 |  |
| thiserror-impl | 2.0.21 | MIT OR Apache-2.0 |  |
| typenum | 1.20.1 | MIT OR Apache-2.0 | test only |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |  |
| utf8parse | 0.2.2 | Apache-2.0 OR MIT |  |
| vcpkg | 0.2.15 | MIT/Apache-2.0 |  |
| wasm-bindgen | 0.2.129 | MIT OR Apache-2.0 |  |
| wasm-bindgen-macro | 0.2.129 | MIT OR Apache-2.0 |  |
| wasm-bindgen-macro-support | 0.2.129 | MIT OR Apache-2.0 |  |
| wasm-bindgen-shared | 0.2.129 | MIT OR Apache-2.0 |  |
| winapi | 0.3.9 | MIT/Apache-2.0 |  |
| winapi-i686-pc-windows-gnu | 0.4.0 | MIT/Apache-2.0 |  |
| winapi-x86_64-pc-windows-gnu | 0.4.0 | MIT/Apache-2.0 |  |
| windows | 0.62.2 | MIT OR Apache-2.0 |  |
| windows-collections | 0.3.2 | MIT OR Apache-2.0 |  |
| windows-core | 0.62.2 | MIT OR Apache-2.0 |  |
| windows-future | 0.3.2 | MIT OR Apache-2.0 |  |
| windows-implement | 0.60.2 | MIT OR Apache-2.0 |  |
| windows-interface | 0.59.3 | MIT OR Apache-2.0 |  |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |  |
| windows-native-keyring-store | 1.1.0 | MIT OR Apache-2.0 |  |
| windows-numerics | 0.3.1 | MIT OR Apache-2.0 |  |
| windows-result | 0.4.1 | MIT OR Apache-2.0 |  |
| windows-strings | 0.5.1 | MIT OR Apache-2.0 |  |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |  |
| windows-threading | 0.2.1 | MIT OR Apache-2.0 |  |
| zeroize | 1.9.1 | Apache-2.0 OR MIT |  |
| zmij | 1.0.23 | MIT |  |

</details>

Embedded C code, outside cargo-deny's view: SQLCipher (BSD-3-Clause-style, Zetetic LLC), SQLite
(public domain), OpenSSL 3.6 (Apache-2.0).

## The dev CLI

`cargo run -p solo-cli -- <command>`; `--help` on each. Commands: `ingest`, `fixture`,
`key`, `metrics`, `timeline`, `delete`, `export`, `wipe`, `pause`, `resume`, `status`,
`exclude`, `retention`, `prune`. Run through the README's walkthrough on this Mac (dev key
file, scratch database):

```
$ solo ingest --persona multi-hat
signals fed: 1043277    events stored: 1100    seconds: 9.10
$ solo key --persona multi-hat          # 15 fields, all "ok", exit 0
$ solo metrics --week
range: 2026-10-05 to 2026-10-11 (local)
active: 63:29  excluded: 0:02  idle: 2:16  locked: 13:18  asleep: 76:05  after-hours: 29:01
switches: 280 (4.4/active hour)   focus blocks: 60
longest focus: /Users/maya/code/sidequest/src/app.rs at 10:55:00 (180 min)
top docs:  https://docs.google.com/document/d/1AbCJobNotes/edit 26:34, /Users/maya/Uni/Algorithms/Lecture07.pdf 6:50, …
$ solo timeline --day 2026-10-07
00:00:00–08:30:00  asleep
08:30:00–08:50:00  active  com.tinyspeck.slackmacgap  Slack | #eng-general
09:00:00–09:08:38  active  com.google.chrome          https://docs.google.com/document/d/1AbCJobNotes/edit
09:08:38–09:09:13  active  com.google.chrome          https://chatgpt.com/c/job-q4-planning   …
$ solo export --out export.json         # 1100 events, no "PLANTED" anywhere
$ solo wipe --yes                       # removed solo.db and the dev key
```

The CLI's own tests (`crates/cli/tests/cli.rs`) cover ingest-then-key with no mismatch,
export with no planted string, wipe refusing without `--yes` and then removing the key, and
delete followed by zero active time for that day.

## What I2 should start with

1. **Push, and read CI first.** Fix Windows and label problems before writing Mac code on top.
2. **`capture-macos` as its own crate**, implementing `solo_capture::Watcher` with `objc2`:
   - frontmost app from `NSWorkspace` activation notifications (an app heartbeat on each
     change, then once a second);
   - focused window title, `AXDocument` path, edited flag and untitled state through
     Accessibility;
   - idle from `CGEventSourceSecondsSinceLastEventType`, with a timeout of your choosing;
   - lock and unlock from the `com.apple.screenIsLocked` / `screenIsUnlocked` distributed
     notifications;
   - sleep and wake from `NSWorkspace` `willSleep` / `didWake`;
   - clock jumps by comparing `Instant` and `SystemTime` each tick (send `ClockJump`).
3. **Browser URLs and private windows on macOS** (AppleScript for Chrome-family and Safari, or
   AX). Without them a bank page's title can land when no extension is installed. This is the
   biggest privacy gap left. Add a planted end-to-end test for it.
4. **The daemon loop (`solod`):**
   - feed the `Recorder` from a channel `Sink`, call `tick()` and `flush()` every second;
   - report the current lock state at start, and `apply_retention()` daily.
   - Consider flushing every 5 s: on this Mac it cut CPU from about 0.03% to 0.01% and WAL page
     writes threefold, at the cost of up to 5 s lost on a crash.
5. **Keychain prompts:** the item's ACL is tied to the binary's code signature. Ad-hoc-signed
   rebuilds will prompt. Sign `solod` with a stable identity (even self-signed) before
   dogfooding, or reads will ask every rebuild.
6. **An OS time-zone provider** for metrics (the CLI uses chrono's `Local`; the daemon can too).
7. **`solo probe`** on top of the recorder's stats, and replay of Ahmad's first real day
   through the same metric code, to check the pulse and jitter assumptions.
8. **Out of scope here, noted for I2 and later:** the daemon process itself, IPC, OS capture,
   any UI, AI, MCP, licensing, sync. None of it was started.
