# solo — build session I1: foundations (event store, privacy, replay, budget)

## Context
I'm building **solo** (a codename), the individual version of my company product mpire, launching as its
own sub-brand. It's a local agent on a person's laptop that understands how they work across every app:
which contexts (job, side project, course, client), when, focus vs fragmentation, and what they left
unfinished. It turns that into a timeline, rhythm insights, open loops, a "where was I" card, weekly receipts
and a local MCP server for Claude and other AI tools.

Two promises decide whether anyone installs it:
- **Safe:** nothing leaves the laptop by default.
- **Light:** the always-on part costs close to nothing in CPU, memory and battery.

This is the **first build session**. It builds the floor every later session stands on: the event model,
the encrypted store, the privacy primitives and the metric queries. It also builds the three ways we'll test
everything after it: synthetic weeks with answer keys, planted privacy traps, and a resource-budget harness.

**It captures nothing from the real OS.** The macOS and Windows watchers are sessions I2 and I3.

## Running unattended
I won't be watching this session.
- **Don't stop to ask.** When a choice comes up, make the reasonable one, write it under "Decisions I made"
  in the report, and carry on.
- **Nothing may wait on a dialog.**
  - Tests use the test key provider, never the real keychain.
  - The one real-keychain test is `#[ignore]`d. Run it once at the end; if macOS shows an access prompt (it
    can when a rebuilt, unsigned binary reads an item), skip it and say so in the report.
- **Stop only if** the `claude/` docs are missing. In that case, write what you found in the report and end.
- Don't push and don't touch the remote.

## Read first (in `~/solo/claude/`)
- `SOLO_BUILD_PLAN.md`: the stack, the rules, the two promises
- `INDIVIDUALS_MARKET_SCAN.md`: what v1 must do and why

## Where to build
1. `~/solo` already holds `claude/` with the docs. Run `git init` and add the remote
   `origin = https://github.com/ahmadelkattan/solo.git` (private, empty).
2. **Leave `claude/` exactly as it is.**
3. A Cargo workspace at the root, with crates under `crates/`. Session reports go in `docs/sessions/`.
4. `.gitignore`: `target/`, `.env*` (except `.env.example`), `.DS_Store`, database files, model files.
5. Commit locally as you go. **I push.**

## Machine
I'm on an older MacBook (macOS 12 Monterey, 8 GB) until a new MacBook Pro arrives on 30 Oct.
- **Check the chip (Intel or Apple Silicon) and say which.**
- **If Rust is missing, install it with rustup without asking**, non-interactively
  (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y`), then load it into the shell
  (`source "$HOME/.cargo/env"`). Report the version you installed.
- No Docker is needed.
- Everything must build on Monterey and on Windows 10/11.

## Stack for this session
- **Rust:** stable, a Cargo workspace; state the version.
- **Store:** SQLite through `rusqlite` with **SQLCipher**, so the file is encrypted at rest. Choose bundled
  with vendored OpenSSL or the system library, and say why.
- **Key:** generated on first run and stored with the `keyring` crate (Mac Keychain, Windows Credential
  Manager), plus a test key provider for tests and CI.
- **Budget harness:** `sysinfo` or equivalent.
- **Tests:** `cargo test` (or nextest, stated).
- **CI:** GitHub Actions on macOS Intel (`macos-13`), macOS Apple Silicon (`macos-14` or newer),
  `windows-latest` and `ubuntu-latest`. It runs when I push, so the session can't see its result: write the
  workflow, run everything you can locally, and mark CI as unverified in the report.
- **Licences:** MIT, Apache-2.0, BSD, ISC, Zlib or unmodified MPL only. Commit a `cargo-deny` config that
  enforces this, and list every dependency's licence in the report.

## What to build

**1. Workspace layout.**
- `crates/core`: event model, store, privacy, metrics.
- `crates/fixtures`: the synthetic persona generator and answer keys.
- `crates/budget`: the resource harness, `solo-budget`.
- `crates/cli`: a dev CLI, `solo` (ingest a fixture, show a timeline, print metrics, delete a range, export,
  wipe).
- `crates/capture`: only the `Watcher` trait and event types that I2 (macOS) and I3 (Windows) will
  implement. No OS code yet.

**2. The event model.** Model it on ActivityWatch's buckets and heartbeats: read its docs for the idea, then
write our own code (don't copy its MPL files).
- **Buckets** per watcher and host:
  - `app`: the frontmost app;
  - `window`: title, document path, URL, edited flag, untitled flag;
  - `afk`: active or idle;
  - `system`: lock, sleep, wake;
  - `browser`: URL, title, domain;
  - `calendar`: reserved for later.
- **A heartbeat API:**
  - the same data within the pulse window extends the last event;
  - changed data starts a new event;
  - gaps close events;
  - clock jumps and sleep are handled.
- **Stable ids:** events carry them for the app (bundle id or exe name) and the document (path or URL),
  never free text alone.

**3. The encrypted store.**
- WAL mode, with `secure_delete` on.
- Schema migrations with a version table.
- A writer that batches inserts; the daemon will call it about once a second.
- It reopens cleanly after a kill mid-write.

**4. Privacy primitives in the core.** All of these apply before anything is written.
- **Exclusions:** these are never stored.
  - App ids, with a default list: 1Password, Bitwarden, KeePassXC, Keychain Access, Dashlane, LastPass and
    similar.
  - Domains: a default banking and health list, plus the user's own additions.
  - Private and incognito windows.

  Excluded time is recorded as "excluded" duration, with no title, app or URL.
- **Redaction:** email addresses and long digit runs (card- or account-like) in titles are masked before
  storage.
- **Controls:** pause and resume capture; delete a range (last hour, today, custom); export everything as
  JSON; wipe (database file and key).
- **Retention:** prune events older than N days (configurable; the free tier will use it).

**5. Metric queries.** Write the definitions once in `docs/METRICS.md`; every later screen uses them.
- Active time (window and app time minus idle, lock and sleep), per app, per document and per domain.
- Switches per hour.
- Focus blocks: continuous time in one document with interruptions under a threshold. Also the longest one.
- Hour-of-day activity profile (for the heatmap).
- After-hours minutes against configured working hours.
- Per-context totals through a mapping table. It stays empty until contexts arrive in I5.

**6. Synthetic personas: the answer key.** A deterministic, seeded generator produces a week of events for
three personas. Each has an answer key computed **independently of the metric code**.
- **Multi-hat builder:**
  - a day job in Google Docs, Sheets, Slack and Zoom;
  - a side project in Cursor or VS Code, GitHub and Claude;
  - a university course in Notion, PDFs and a course portal;
  - ChatGPT used across all three;
  - evenings and weekends.
- **Freelancer:** two clients' documents and domains.
- **Employee:** a meeting-heavy day in Outlook, Teams and Excel.

Every fixture **plants privacy traps**: a secret string in a password manager's window title, a private
browsing window, a banking domain, and an email address and a card-like number in titles.

## The tests — this is the deliverable
Each test should fail on a broken design, not just pass on a working one.

1. **Heartbeat merge:** identical data within the pulse window merges; changed data splits; gaps, sleep and
   clock jumps close events correctly.
2. **Replay to the key:** each persona week, replayed through the heartbeat API, reproduces its answer key
   exactly: active time, minutes per app, document and domain, switches per hour, longest focus block,
   after-hours minutes.
3. **Planted secrets never land:** no planted string appears in the decrypted database **or in the raw file
   bytes**. Excluded time is counted, with no detail.
4. **Encryption at rest:** the file can't be opened as plain SQLite, no planted title is visible in its
   bytes, and the wrong key fails.
5. **Delete is real:** after "delete last hour", those events are gone from every query, and their strings
   aren't in the file bytes after a checkpoint.
6. **Wipe:** the database and the key are gone, and a fresh start creates new ones.
7. **Crash safety:** kill the writer mid-batch (as a child process) a hundred times. The store always
   reopens and loses at most the unflushed batch.
8. **Budget smoke:** `solo-budget` drives realistic load into the store for 2 minutes: one window heartbeat
   a second, about 10 app switches a minute, and browser events. It reports CPU % and memory (p50, p95,
   max).
   - Record the numbers on my Mac. CI prints them per OS when I push.
   - The core's share of the budget: under 0.5% average CPU and under 40 MB.
   - If it misses, explain why rather than loosen the target.
9. **Cross-OS:** the workflow runs all of the above on macOS Intel, macOS Apple Silicon, Windows and Linux.
   Verified when I push.

## Rules
- **No secrets in source**, ever. Add a pre-commit check that refuses anything that looks like a key.
- **Subagents:** up to three for disjoint work (for example, the fixture generator while you write the
  store). Use `mechanic-sonnet` for mechanical work. You own the event model and the metric definitions.
- **Out of scope:** OS capture, the daemon process, IPC, any UI, AI, MCP, licensing, sync. If you're
  tempted to start any of them, note it for I2 instead.

## Output
1. `~/solo`, committed, with a `README.md` saying how to build, run the CLI on a fixture, and run the tests
   and the budget harness.
2. `docs/METRICS.md`, with every metric's definition.
3. **`docs/sessions/session_I1_foundations.md`**:
   - **What is proven:** each test, pass or fail, and how you know it can fail.
   - **What is assumed and not yet proven:** especially what may behave differently with real OS events in
     I2 and I3, and everything CI must still confirm.
   - **Decisions I made** while running unattended, each with its reason.
   - The Rust version (and whether you installed it), every crate with its licence, and the SQLCipher build
     choice.
   - Budget numbers on my Mac, with the chip.
   - What I2 should start with.
