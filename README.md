# Kudu

Kudu is a private, lightweight layer above all the apps and AI tools on your laptop. It learns
how you work across them (what you use, what for, and where each piece of work stopped) and
keeps all of it on the laptop.

> **Status: paused (since October 2026).** This is the engine, built over eight sessions and
> tested on real machines. There's no installer or signed build yet, and the dashboard isn't
> built. See [what works](#what-works-today) and [what doesn't](#not-built-yet).

## Why

People now juggle dozens of apps, and a new AI tool or agent shows up every week. Kudu doesn't
compete with any of them. It sits above them and answers questions like:

- what did I actually work on this week, per job, side project or course?
- which tool do I use for what? ("ChatGPT for finance, Claude for code")
- where did I stop on this piece of work, and in which app?

To be worth running all day it has to keep three promises, and every session tests them:

- **Private.** Nothing leaves the laptop. The store is encrypted. Excluded apps, private
  windows and banking pages are never recorded. Pause, delete, export and wipe always work.
- **Light.** The daemon stays under 0.5% of one CPU core and 30 MB of memory. The AI runs
  only in batches: on its own only when you're away and plugged in, and never on a low battery.
- **Above all your tools.** It works the same across every app, browser and AI tool, with one
  OS permission on a Mac (Accessibility) and none on Windows. No screen recording, no
  keylogging.

## What works today

- **A daemon for macOS and Windows** that records the app in front, its window title and
  document, idle, lock and sleep. On a Mac it runs under launchd; on Windows it runs as a
  supervised login item. The CLI talks to it over a local socket or named pipe that only you
  can open. There's no TCP port.
- **An encrypted store**: SQLCipher, with the key in the macOS Keychain or Windows Credential
  Manager. Emails and long numbers are redacted before anything is written.
- **A browser extension** for Chrome, Edge, Brave and Arc. It sends the active tab's domain and
  title (never the page's content) through native messaging. Private windows and excluded
  domains are dropped in the extension and again in the core.
- **Contexts and activity types.** Kudu proposes your contexts from your own repositories,
  folders and sites, and you confirm them. Then every stretch of work gets a context and a type
  (coding, writing, analysis, …). Rules come first. A 0.8B local model (Qwen3.5 in llama.cpp)
  handles only what the rules can't place. It runs in a sidecar process with no network and no
  file writes, and exits after each job.
- **A tool registry** of about 60 AI, docs, mail, chat, design and code tools, so ChatGPT in
  Chrome counts as ChatGPT.
- **The CLI**: `status`, `probe`, `timeline`, `metrics`, `tools`, `contexts`, `classify`,
  `label` (a terminal UI to label your own day) and `eval`.

## Not built yet

The dashboard and menu-bar popover, "where was I" cards, weekly receipts, the "Start with
Kudu" launcher, a local MCP server, the Safari and Firefox extensions, and signed installers.

## Numbers

All measured, not estimated. The full context is in the [session reports](docs/sessions/).

| | |
|---|---|
| Daemon on a real day (2015 MacBook Air, Intel i5) | 0.053% of one core, 6.6 MB, 0.96 wakeups a second |
| Daemon on Windows, one hour under load | 0.031% of one core, 13.7 MB working set |
| Browser tab switch → stored | 48–108 ms |
| A day's local-model job (11 items, same old Mac) | 15 s, 650 MB peak, all in the sidecar, which then exits |
| Contexts placed correctly on 3 synthetic persona weeks | 98.4%, 99.6%, 100% |
| Activity types, rules plus the model, on the same weeks | 91.7%, 90.7%, 97.1% |
| Writer killed 100 times mid-batch | no acknowledged batch lost |

## How it's tested

The tests are the deliverable. Every session ends with tests that can fail and a report of
what is proven and what is only assumed.

- **Synthetic persona weeks with answer keys.** Three made-up people (a multi-hat builder, a
  freelancer, an employee) each have a full week of signals and an independent answer key,
  second by second. Every metric has to reproduce its key.
- **Planted privacy traps.** Secret strings go into excluded apps, private windows and file
  names. The tests then scan the database, its free pages, the WAL and the raw file bytes,
  with an independent SQLCipher page decryptor.
- **A mutation check** (`scripts/mutation-check.py`): 125 deliberate breakages of the design,
  and each one has to make a named test fail. On Linux, 110 of 110 are caught; the other 15
  only run on a Mac or on Windows.
- **End-to-end tests on real apps**: TextEdit and Preview on the Mac; Word, Excel and
  PowerPoint through COM on Windows; headless Chrome for the extension. They refuse to start
  while someone is using the machine.
- **A budget harness** that measures CPU, memory and wakeups from outside the process, in CI
  and on real machines.
- **CI** on macOS Intel, macOS Apple Silicon, Windows and Linux, with clippy, rustfmt,
  [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) (licences and advisories) and a
  secret scan.

## A few things the real days showed

- **AI chat apps are a blind spot for the OS.** On my own days, 58% of active time was in the
  Claude desktop app, whose window is titled "Claude" whatever the conversation. Rules could
  place only about 10% of a real day, against 97–100% of the synthetic weeks.
- **Spinners flood a tracker.** Claude Code's spinner changes the Terminal tab's title every
  second, about 850 events an hour. Folding title-only changes in the core took one session's
  real Terminal titles from 4,031 events to 55.
- **"Allow" is not "Always Allow".** For unsigned builds, a macOS Keychain item keeps one hash
  per approved build. So a rebuild can be readable from the terminal but not by the daemon.
  The installer now checks with the installed binary before it swaps daemons.
- **On a lid close, macOS sends sleep 1.5 s before lock.** Both orders are tested now.
- **Memory-mapping the model counted it twice**, because llama.cpp repacks the weights. Reading
  the file instead cut the peak from 793 MB to 681 MB.

## Architecture

```mermaid
flowchart LR
  subgraph OS["OS signals"]
    mac["macOS watcher<br/>NSWorkspace, Accessibility"]
    win["Windows watcher<br/>WinEvent hooks, captions, Office via COM"]
    ext["Browser extension<br/>(native messaging)"]
  end
  mac --> daemon
  win --> daemon
  ext --> daemon
  daemon["kudu daemon<br/>privacy rules → heartbeat merge"] --> store[("Encrypted store<br/>SQLCipher")]
  cli["kudu CLI"] <-->|"local socket / named pipe"| daemon
  daemon -.->|"idle, on power"| job["classify job"]
  job <-->|"stdin / stdout"| model["model sidecar<br/>llama.cpp, sandboxed"]
```

One Rust workspace, with the core shared by both OSes:

| crate | what it is |
|---|---|
| `crates/core` | the event model, heartbeat merge, encrypted store, privacy rules, metrics, contexts and the tool registry |
| `crates/watcher` | the watcher's state machine, shared by both OSes and tested against a fake OS |
| `crates/capture-macos`, `crates/capture-windows` | the OS-specific watchers; the core never depends on them |
| `crates/daemon` | the always-on recorder, its socket or pipe, the login item, the extension's native host |
| `crates/cli` | the one `kudu` binary: the daemon and every command |
| `crates/classify` | the context suggester, the model's client and batch job, the label tool, the eval |
| `crates/model` | the model sidecar: llama.cpp behind stdin and stdout, in its own workspace |
| `crates/fixtures` | the three persona weeks with their answer keys and planted traps |
| `crates/budget` | the resource-budget harness |
| `crates/testkit`, `crates/e2e` | the independent page decryptor, and the end-to-end tests on real apps |
| `crates/brand` | every name Kudu leaves on a machine, in one place, enforced by a test |
| `extension/` | the browser extension (Manifest V3, plain JavaScript) |

## Try it on a synthetic week

This needs no install and no permissions, and runs on macOS, Windows or Linux. You need Rust
1.89 or newer, a C compiler and Perl (for the OpenSSL that SQLCipher builds against).

```sh
git clone https://github.com/ahmadelkattan/kudu && cd kudu
cargo build -p kudu-cli          # the first build compiles SQLCipher and OpenSSL: a few minutes

mkdir -p /tmp/kudu-demo
export KUDU_DB=/tmp/kudu-demo/kudu.db
export KUDU_DEV_KEY_FILE=/tmp/kudu-demo/dev.key   # demo only: the key in a plain file

./target/debug/kudu ingest --persona multi-hat     # a week of a job, a side project and a course
./target/debug/kudu metrics --week
./target/debug/kudu timeline --day 2026-10-05
./target/debug/kudu contexts suggest --days 1000   # what Kudu thinks your contexts are
./target/debug/kudu contexts confirm s220efa --days 1000 --name "Day job" --mode job
./target/debug/kudu classify --day 2026-10-05 --no-model   # each stretch: context, type, and why
./target/debug/kudu wipe --yes
```

Installing the real daemon on a Mac or Windows PC, the end-to-end tests and the budget harness
are covered in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). The specs are in
[docs/EVENTS.md](docs/EVENTS.md), [docs/METRICS.md](docs/METRICS.md) and
[docs/CONTEXTS.md](docs/CONTEXTS.md).

## How it was built

I designed Kudu and built it in October 2026 in eight long, unattended Claude Code sessions:
I1 to I5, a rename, and two follow-ups. Each session started from the last one's report and
ended with its own: what it proved, what it assumed, the decisions it made and the budget
numbers. They're all in [docs/sessions/](docs/sessions/).

## License

[MIT](LICENSE). The local model's weights aren't in this repository; Kudu downloads them on
first use and checks their SHA-256 (Qwen3.5-0.8B, Apache-2.0).
