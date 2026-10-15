# Session I2b: Windows merged on the Mac, then what the first real day showed

15 October 2026, on the old MacBook Air (Intel Core i5-5350U, 2 cores / 4 threads, 8 GB,
macOS 12.7.6), unattended, with no UI driving. You used the Mac for most of the session (Excel,
the Claude app), and Kudu Dev kept recording your day throughout: I read it only over its socket
and never restarted it.

**Headline.**
- **Windows is on `main`.** You asked mid-session to merge `win/i3b` instead of `win/i3`: it holds
  all of I3 and I3b's fixes and tests. I applied I3's CI patch on it, and everything passed on
  the Mac with **no macOS breakage**: 168 tests, clippy, fmt, `cargo deny`, and 62/62 mutations
  (5 Windows-only ones skipped). The merge is `eb5be6d`.
- **Sleep was recorded. The report misread it.** Both of the night's lid closes are in the
  store, to within 2–4 s of macOS's own power log. "asleep 0:00" came from
  `kudu metrics --day today` run at 01:44 on the 15th, but the sleep was on the 14th (20:12 to
  22:26: 2 h 14 m, the very gap the status showed). So I fixed what misled the reading, and made
  sleep sturdier:
  - the status now splits a tick gap across a sleep from one while awake;
  - the nightly script picks the day that was just worked;
  - a missed wake notification can't stop recording past the next unlock;
  - tests replay the real order: sleep **then** lock on a lid close. That is the reverse of the
    order the brief expected.
- **Focus blocks fall back to the window** when there's no document: same app, same non-empty
  title, same interruption rule. **Your real days now have focus: 2 blocks on the 14th and 4 on the 15th, where both had 0.**
- **The WAL stays under 512 KB** (it was 3.9 MB beside a 92 KB database). `kudu status` shows the
  disk use.
- **`scripts/dogfood-macos.sh`** writes the nightly section, and **the README's alias works**
  with the space in the path.
- **Tests:** 183 pass (Part A: 168), 10 ignored. The mutation check catches 75/75
  (13 new), with 5 Windows-only ones skipped. **Budget:** the I2b daemon, 30 minutes under launchd: 0.040% of one core, 9.1 MB, 0.90 wakeups a second (R1: 0.036%, 9.1 MB, 0.94).

## Part A: `win/i3b` verified on the Mac and merged

| step | result |
|---|---|
| branch | `win/i3b` (`d3c5bdc`): I3's four commits and I3b's four on top. `win/i3` is its ancestor, so merging `win/i3b` merges both |
| the CI patch | `docs/sessions/session_I3_ci_workflow.patch` applied cleanly: commit `bbd671f` |
| `cargo test --workspace` | **168 pass, 0 fail, 10 ignored** (R1 on the Mac: 155; the Windows-only tests don't build here) |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo fmt --all --check` | clean |
| `cargo deny check` | advisories, bans, licences and sources ok |
| `python3 scripts/mutation-check.py` | **62/62 caught**, 5 skipped (the pipe's three, the Windows lock, the supervisor: Windows-only code) |
| macOS breakage from the move to `crates/watcher` | **none**. All five places I3 touched build, test and lint as they are |
| the merge | `eb5be6d`, `--no-ff`, no conflicts. `claude/` and `docs/dogfood.md` are exactly as they were on `main` |

The CI patch is on `main` now, so Part B's commits don't carry `[skip ci]`.

**CI itself can't run at the moment.** Every run on `win/i3` and `win/i3b` since I3 failed in
2–8 s. GitHub never started the jobs: "recent account payments have failed or your spending
limit needs to be increased". The last run on `main` (`38606918074`, "Docs: plan after R1")
passed on every job. Once billing is fixed, your push runs the new workflow for the first time.

## Part B: the fixes

### 1. Sleep: recorded all along, and now harder to misread or lose

**What the real night shows.** I read the store over the socket (`kudu timeline`, and the
system events from `kudu export`, which never left the scratch folder) next to `pmset -g log`:

| macOS's power log | Kudu Dev's store |
|---|---|
| 20:12:01 lid closed, display off. Sleep notifications 20:12:16; the machine asleep about 20:12:34 (apsd took 17 s to acknowledge) | `asleep` from **20:12:02.880**; `locked` from **20:12:04.408** |
| 22:26:40 woken (lid opened) | `asleep` until **22:26:44.016**, then `locked` until **22:26:58.361** (your unlock) |
| 23:58, 00:57, 01:12, 04:38: display off only. Sleep was held off by `caffeinate` and the Claude app (`pmset -g`: "sleep prevented by caffeinate, Claude") | `locked` from 15 s later each time (when the screen locked) until each unlock; no `asleep`, correctly |
| 07:51:11 lid closed; 13:08:41 woken | `asleep` 07:51:13 to 13:08:43, `locked` 07:51:14 to 13:08:46 |

- `kudu metrics --day 2026-10-14` says **asleep 2:14**, and `--day 2026-10-15` says **asleep 5:17**.
- The watcher's longest gap that night was 8,045,737 ms. That is exactly the time from its last
  tick before the freeze (20:12:34) to the wake (22:26:40).

**Why it looked missing.**
- The 01:44 report ran `--day today`, which was the 15th, and nothing slept on the 15th before
  01:44.
- The status's gap counter covers the whole run, not one day, and it counted a sleep as the timer
  being late.

None of the brief's candidates happened:
- **Notifications reached the LaunchAgent's run loop.**
- **No sleep came while already locked.** The lock came 1.5 s *after* `willSleep`.
- **No dark wakes** while Kudu ran (Power Nap is off).
- **Display sleep before system sleep happened, and doesn't matter.** Display-only sleeps are
  recorded as the lock that follows them, and the system sleeps were seen directly.

**What I changed:**
- **The status splits the gaps** (`crates/watcher/src/core.rs`, `WatcherStatus`).
  - A gap with a sleep or wake notification inside it is the sleep's.
  - The rest are the timer's lateness: `max_awake_gap_ms` and `late_awake_ticks`.
  - It also counts sleeps, wakes, wakes with no sleep before them, and sleeps ended at an unlock.
  - The CLI prints durations people can read. The budget's test daemon showed:
    `watcher: 1817 ticks (longest gap 1.7 s, 1.7 s while awake; 0 late, 0 while awake), 0 sleeps, 0 wakes, …`.
    Your daemon still runs the old build, so its line keeps the old fields (now readable:
    `longest gap 5 h 16 m 57 s, 10 late`) until you reinstall.
- **A missed `didWake` ends at the next unlock notification.**
  - Nobody unlocks a sleeping Mac, so recording can't stop for good, as with a missed unlock
    (decision 2).
  - Only the notification counts, not the 30-tick session poll. The poll can read "unlocked"
    in the second before a lid-close lock lands, while the machine is going to sleep.
- **`unlock` resumes whenever recording was off**, not only when the screen was locked. A poll
  may already have cleared the lock during that same race.
- **`--day last`** and the nightly script (fix 4) report the evening just worked.

**Tests (each one can fail):**

| test | what it replays | caught by mutation |
|---|---|---|
| `watcher` `the_real_lid_close_sleep_then_lock_then_wake_then_unlock` | 14 Oct's offsets: sleep +2.88 s, lock +1.53 s later, 31 s of ticks to the freeze, the 8,045,737 ms gap, 3.7 s of ticks before `didWake`, the unlock 14.3 s after. Exactly Sleep, Lock, Wake, Unlock, and nothing between; recording resumes at the unlock; no window read while asleep or locked; longest gap = the sleep, awake gap 1 s, 1 late tick and 0 awake | "a gap across a sleep counts as the timer running late" |
| `watcher` `locked_then_asleep_then_awake_then_unlocked` | the brief's order (lock, display sleep, system sleep, wake, unlock): the wake must not resume on a locked screen, even with the session polled | "a wake also ends the lock" |
| `watcher` `a_dark_wake_records_nothing` | ticks during a sleep with no `didWake` and an hour without input: nothing sent, still asleep | — |
| `watcher` `a_missed_wake_ends_at_the_unlock` | no `didWake`; the session poll reads "unlocked" during the sleep (no wake from that); the unlock notification sends Wake, recording resumes; a late `didWake` is counted, not acted on | "a missed wake never ends" |
| `kudu-core` `store::a_real_lid_close_is_asleep_then_locked_then_active` | the same signals through the recorder, the store and the metrics: active, asleep 2 h 14 m, locked 14.3 s, active, with no untracked second between; the sleep stored in hour-long pieces | "the core ends the lock at the wake" |

**Pulse and jitter against the real watcher stats.** The pulse is 5 s and the jitter 1 s.
- At 01:44: 12,690 ticks in 5 h 45 m 45 s of uptime.
  - The one gap across the sleep: 8,046 s. That leaves 12,699 s awake for 12,690 ticks, one
    tick every 1.0007 s. The 0.5 s tolerance never drifted the timer.
  - 4 late ticks (over 2 s): one was the sleep, so 3 while awake, 0.024%.
- At 14:00 (37,724 ticks, two sleeps): 10 late. Each sleep is one of them, so at most 8 came
  while awake. The old build can't say exactly; the new status line does.
- **The awake gaps that matter are those over the 5 s pulse**, because only they split events.
  - The store has exactly one in 17 hours: **6.7 s**, at 13:08:57, 11 s after the Mac woke from
    5 h 17 m. Every other gap between consecutive app or window events is covered by a recorded
    lock or sleep.
  - The `afk` bucket bridged that hole: its 4 s bridge steps covered it. It shows as 6.7 s
    untracked.
- **Verdict: both constants hold.** A 5 s pulse with a 1 s tick leaves 4 s for the timer to be
  late. The Mac exceeded that once, by 1.7 s, while catching up after a long sleep. It cost
  6.7 s in a day. Raising the pulse would make real gaps (a crash, a frozen app) look like
  activity for longer.
- From now on the status line says the awake gap directly, so the next session can check it from
  the dogfood notes.

### 2. Focus blocks need a document: a window fallback

**The rule** (`docs/METRICS.md` §2, "Focus blocks"). Every active instant has at most one
**subject**:
- its document, if it has one;
- otherwise its **window: the app and its title, if the title isn't empty**;
- otherwise none.

The scan is unchanged, run over subjects: interruptions under 120 s don't end a block, a lock or
a sleep always does, and the shortest listed block is 10 minutes.

**Why these details** (also in METRICS.md):
- **The same interruption rule and minimum as documents.** A window block and a document block
  mean the same thing, and one scan finds both.
- **The title, not the app alone.** Where an app names the conversation (Slack's channel, Mail's
  message, Teams' chat), switching conversations for more than two minutes is a switch, as
  switching documents is. Claude's title never changes ("Claude"), so for Claude the subject is
  in effect the app, which is what the 66 minutes needed.
- **A document always wins.** An instant has one subject, so nothing counts twice. Terminal
  already reports its working folder as the document, so it was already covered.
- **An empty title is no subject.** Safari's hidden pages, Finder's desktop, and apps without
  the grant say nothing about what was in front. Counting them would make every long browsing
  stretch "focus". Once the extension (I4) gives pages their URL, the URL is the document.

**What changed:**
- `FocusBlock` has `doc` (now optional), `app` and `title`. The new fields default when absent,
  so the new CLI reads an old daemon's metrics.
- `kudu metrics` prints a window block as `Claude (com.anthropic.claudefordesktop)`.

**The answer keys,** independently (`crates/fixtures/src/key.rs`):
- Each per-second cell now carries METRICS.md §1.3's title, from hand-written expectations:
  - an app marked `App::browser` stores an empty title (Chrome and Edge in the personas);
  - `stored_title(...)` is written by hand where redaction changes the title (the Outlook,
    Gmail, card, SSN and payroll traps);
  - otherwise the raw title.
- The key's scan is a separate implementation over `Subject::{Doc, Window}`. It never calls the
  core.
- **The three committed keys were regenerated, and only the focus fields changed:**

| persona | focus blocks (≥ 10 min) | of which windows | the windows | longest |
|---|---|---|---|---|
| multi-hat | 60 → 72 | 12 | Slack `#eng-general` ×7, Zoom Meeting ×5 | 180 min, unchanged (a document) |
| freelancer | 48 → 60 | 12 | Mail's inbox ×7, Figma's file ×5 | 420 min, unchanged |
| employee | 10 → 36 | 26 | Outlook's inbox ×16, a Teams meeting ×10 | 55 → **180 min, Outlook's inbox** |

**Tests:**
- **Core unit tests** (`metrics::tests`):
  - the real day's shape: Claude with 94 s and 17 s glances at a hidden Safari page makes one
    block, and the Safari time is an interruption;
  - a document wins over its window's title;
  - another title of the same app is another window;
  - no title, or no window, is no subject.
- **A hand-checked key test** (`hand_checked::a_window_without_a_document_is_focus_and_a_hidden_page_is_not`):
  it proves the key's own scan by hand.
- **The replay of all three persona weeks** (core = key, field by field). It passed on the first
  run after both were written.
- **Mutations:**
  - "no window fallback";
  - "an empty title is a window";
  - "the app alone";
  - "the core's fallback differs from the key's", which only the replay catches;
  - "the key has no window fallback".

**Your real days with the new rule** (the core's code on the exported events, in a scratch
example that isn't committed):

| day | before (documents only) | now |
|---|---|---|
| 14 Oct | 0 blocks; longest 2 min (the repository folder in Terminal) | **2 blocks**: Claude 33 min from 22:42; AnyDesk's remote session 16 min from 23:18 |
| 15 Oct (to 14:20) | 0 blocks; longest 13 min (an Excel file, after 13:57) | **4 blocks**: Claude 38 min from 00:05, Claude 50 min from 01:32, Claude 26 min from 13:08, the Excel file 13 min from 13:57 |

The "66 minutes in Claude" from the first report is the 00:05 and 01:32 blocks. Locks at 00:57
and 01:12 split it, and a lock always ends a block.

The AnyDesk block's title is the remote desk's id, which redaction stores as `[number]`. It is
one subject per remote machine, which is right for a remote-support session.

### 3. Disk: the WAL stays small

- **`PRAGMA wal_autocheckpoint = 100`** (SQLite's default is 1000 pages, about 4 MB).
  - On the real day the store wrote 45 pages a minute, so this is a checkpoint about every two
    minutes.
  - It runs inside a flush the daemon makes anyway, so it adds **no wakeup**. Each checkpoint
    copies the few pages that changed and syncs twice.
  - **The cost is disk writes, not CPU** (measured with and without, under Budget): the real
    daemon wrote 9 KB a minute to disk, about 13 MB a day, where before almost nothing left the
    page cache until the WAL reached 4 MB.
- **`PRAGMA journal_size_limit = 512 KiB`.** When a large transaction (a `kudu delete`, a
  retention prune) grows the WAL past it, the write that starts the WAL over after the
  checkpoint truncates it back.
  - A const assertion keeps the steady state (100 pages plus a flush, about 0.5 MB) under the
    limit, so normal use never truncates.
- **Crash safety is unchanged.** It is still WAL with `synchronous = NORMAL`. A checkpoint never
  loses a committed transaction, and a kill during one leaves the WAL to be replayed at the next
  open. I1's 100-kill crash test passes with the new settings.
- **Test** `store::the_wal_stays_small_after_checkpoints`:
  - 1,500 one-second flushes write more than 1,200 pages, and the WAL never passes 512 KiB;
  - then one 4,000-event transaction grows it past the limit, and the next five flushes cut it
    back;
  - the integrity check passes;
  - the pragmas are read back last, so a missing setting is caught by its effect.
  - Mutations: "the default checkpoint", "no journal size limit".
- **`kudu status` shows the disk use:**
  `disk: 4.2 MB (database 204 KB, WAL 3.9 MB, shared memory 32 KB)` (your store right now, on
  the old build). `status --json` has a `disk` object.
  - The CLI computes it from the store's path, so it works with any daemon, and without one.
  - The default data folder holds nothing else with any size (the lock file and the socket are
    empty).
  - Test `cli::status_reports_the_stores_disk_use`; mutation "no disk line".
- **Your 3.9 MB WAL goes away at the reinstall.** The old daemon's clean close checkpoints it.

### 4. `scripts/dogfood-macos.sh`

```sh
scripts/dogfood-macos.sh                # the last day with activity
scripts/dogfood-macos.sh 2026-10-14     # a given day
scripts/dogfood-macos.sh --budget       # also the 10-minute budget run
scripts/dogfood-macos.sh --out FILE     # somewhere else than docs/dogfood.md
```

**What it appends to `docs/dogfood.md`:** a dated section with
- the status;
- the day's metrics;
- the last 40 lines of its timeline;
- the data folder's `du` and listing;
- with `--budget`, `kudu-budget` attached to the running daemon for 10 minutes;
- an empty "Notes" list for you.

**How it picks the day.** The default is **`--day last`**, new in the CLI for `metrics` and
`timeline`:
- the last day with active time, where a day ends at **05:00** the next morning;
- so at 01:54 on the 15th it names the 14th, even though the 15th already has activity;
- days with no activity are passed over, up to two weeks back.
- Tests: `last_day_after_midnight_is_the_evening_just_worked`,
  `last_day_passes_over_days_without_activity`; mutation "a day ends at midnight".

**What it never does:**
- **It never opens the store or reads the Keychain.** It asks `status --json` first and stops
  if no daemon answers. Without a daemon the CLI would open the store itself, which reads the
  Keychain and may ask.
- **It uses the installed app's binary,** so the CLI matches the daemon. For an older daemon
  that doesn't report its socket, the socket path is the one beside the store.
- **It types no name.** Every name comes from the brand, so the brand scan passes.

**Checked here** (to a scratch file, never `docs/dogfood.md`):
- with this build's CLI against your running daemon, over its socket:
  - the default picked **2026-10-15**, correct at 14:21;
  - `2026-10-14` gave the 14th, with `asleep: 2:14`;
  - the section has the status (with the new `disk:` line), metrics, timeline and disk;
- **with no daemon** (a scratch store): it stopped with "the daemon isn't running for this
  store", exit 1, and created no file;
- `--budget` wasn't run through the script. It calls `kudu-budget --pid` exactly as the budget
  below did.
- One thing to know: your installed binary is the old build until you reinstall. Until then
  `--day last` doesn't exist there, so tonight's run needs the reinstall first (step 2 below).

### 5. The README's alias

`alias kudu='"$HOME/Applications/Kudu Dev.app/Contents/MacOS/kudu"'`, in the README and in
`scripts/install-macos.sh`'s closing message, which printed the same broken line. I checked both
forms in zsh and bash:
- **the old one:** `/Users/…/Applications/Kudu: No such file or directory`;
- **the new one:** `kudu 0.1.0`.

## Tests and mutations

- **`cargo test --workspace`:** 183 pass, 0 fail, 10 ignored (Part A: 168).
- **Clippy** (`-D warnings`) and **fmt** are clean.
- **The mutation check:** **75/75 caught**, 5 skipped (Windows-only). The 13 new ones:
  - **sleep (4):** the gap counted as lateness; a missed wake never ends; a wake ends the lock;
    the core ends the lock at the wake;
  - **focus (5):** no fallback; an empty title counts; the app alone; core and key differ; the
    key has no fallback;
  - **disk (3):** the default checkpoint; no journal size limit; no disk line;
  - **`--day last` (1):** a day ends at midnight.
- **I fixed a brand scan that `main` was already failing.** Your `docs/dogfood.md` holds real
  timelines, and they name this Mac's repository folder, which keeps the codename. The "no old
  name" scan flagged its 6 lines. The dogfood log is data, like the session reports, so it is now
  excepted the same way (decision 6). `win/i3b` never had the file, so Part A's run couldn't see
  it.

## Budget (this Mac)

The release build (thin LTO), measured from outside by `kudu-budget`.
- **You were using the Mac** throughout (Excel, the Claude app), and your own Kudu Dev daemon ran
  beside the test one.
- **No scripted switching** (this session drives no UI) and **no Accessibility** for the test
  daemon: it's an unbundled binary.

### The daemon, 30 minutes under launchd

A test label (`com.yourkudu.kudu.dev.budget`) on a scratch store with a dev key file, installed
by the release binary's `kudu install --allow-unbundled`, measured 14:16–14:46, then uninstalled.
Your daemon (pid 74443) was never touched.

| | I2b, 30 minutes | R1, 30 minutes | internal target | public promise |
|---|---|---|---|---|
| **CPU, average** | **0.040% of one core** (0.010% of the machine) | 0.036% | < 0.5% | < 1% |
| CPU per 5 s window | p50 0.039%, p95 0.053%, max 0.089% | p50 0.035%, p95 0.051%, max 0.074% | | |
| **memory** | **RSS p50 7.9 MB, p95 8.0 MB, max 9.1 MB**; footprint max 2.5 MB | p50 7.8, p95 9.1, max 9.1 MB; footprint 2.5 MB | < 30 MB | < 100 MB |
| **wakeups** | **0.90 a second** from interrupts, 0.61 of which woke the idle package; p95 per 5 s 1.20 | 0.94 (0.30), p95 1.20 | < 2/s | |
| writes | 672 SQLite pages, 22.4 a minute; OS physical writes 9 KB a minute | 650, 21.7 a minute; 0 KB a minute | | |
| the half hour | 1,817 ticks, longest gap 1.7 s, 0 late; 5 app switches | 1,810 ticks, 1.8 s, 0 late | | |

**Verdict: PASS**, and unchanged from R1 within noise.
- **CPU and memory** are within 0.004% of one core and 0.1 MB.
- **The wakeups** are the same in total (0.90 against 0.94 a second). More of them found the
  package idle (0.61 against 0.30). That share follows what else runs: the CPU is idle more often
  when the person at the Mac is reading than when a script switches apps. The daemon's own timer
  is unchanged: one tick a second with 0.5 s tolerance.
- **The test store's WAL ended at 402 KB**, under the 512 KiB limit, after 699 pages written.

### The core alone, 2 minutes, with and without the WAL settings

`kudu-budget --duration 120`: one window heartbeat a second, 14 app switches a minute, browser
events, a flush every second. That is about 160 pages a minute, 3.5× the real day's rate. To
separate the WAL change from noise, I ran it twice with this session's store and twice with the
same build minus the two pragmas, alternating:

| run | CPU, one core | OS physical writes |
|---|---|---|
| without the WAL settings, 1 | 0.056% | 0 KB a minute |
| with them, 1 | 0.055% | 372 KB a minute |
| without, 2 | 0.057% | 0 KB a minute |
| with, 2 | 0.064% | 244 KB a minute |
| with (the first run, alone) | 0.067% | 158 KB a minute |

R1 measured 0.048% and I1 0.052% on this run. Memory: RSS 4.9 MB, as before.
- **CPU: no difference beyond noise.** 0.055–0.067% with against 0.056–0.057% without. It is
  higher than R1's 0.048% in both variants, so that difference comes from the machine's load
  today, not the change.
- **Disk writes: this is the cost.** A checkpoint every 100 pages writes the changed pages into
  the database file. Without it, nothing reached the disk in two minutes: the WAL stayed in the
  page cache, growing toward 4 MB.
  - The real daemon above wrote 9 KB a minute: about 13 MB a day of physical writes for a store
    that holds a day in a few hundred KB.
  - **That is small, and it is the price of a WAL that stays small.** On an SSD it is noise
    (macOS itself writes far more). It adds no wakeups: the checkpoint runs inside the flush.

## Decisions I made

1. **I merged `win/i3b`, not `win/i3`** (your instruction mid-session). It holds all of I3.
2. **A missed wake ends at the unlock *notification*, not from input or the session poll.**
   - **Input was the other candidate.** But dark wakes run the timer with nobody there, and
     `HIDIdleTime` may not count time asleep. Input-based "wake" risked recording a dark wake as
     activity.
   - **The poll can race a lid-close lock** (above).
   - **An unlock can't happen on a sleeping Mac.**
   - The limit: a Mac with no password after sleep sends no unlock. That stays a hole if
     `didWake` is ever missed. Nothing suggests it is: both real wakes arrived.
3. **No sleep is inferred from a tick gap.** A long awake gap still shows as untracked, which is
   honest: the process didn't run, and the status now says how long.
4. **The focus fallback uses §1.3's title, which is the window's**, and requires it to be
   non-empty. Two alternatives were rejected:
   - the app alone would merge Slack's channels, Mail's messages and Teams' chats into one block;
   - an empty title says nothing about what was in front.
5. **The keys' titles are hand-written expectations, as their docs and domains always were.**
   - **Default: the raw title.** It is written in the content table; redaction is never computed.
   - **`stored_title(...)`** where redaction changes it.
   - **Empty for `App::browser`,** the browsers-fail-closed rule.
6. **`docs/dogfood.md` is excepted from the "no old name" scan**, like `docs/sessions/` and
   `claude/`.
   - **Why:** it is real output. Terminal's working folder is the repository's, and the plan
     keeps that folder's codename.
   - **The other way would have been worse:** filtering every timeline line through a rename
     would make the log disagree with the store.
7. **The WAL settings are 100 pages and 512 KiB.** About 0.5 MB in steady state, under the
   limit by construction, with a checkpoint every couple of minutes at the real day's write rate.
   - **Smaller would checkpoint more often,** for a few hundred KB saved.
   - **Truncating at every checkpoint** (`journal_size_limit = 0`) would shrink and regrow the
     file every cycle.
8. **The disk line is computed by the CLI, not the daemon.** It works with an old daemon (yours
   until you reinstall) and without one. It counts the store's files, which in the default data
   folder is the whole folder.
9. **A day ends at 05:00 for `--day last`.**
   - **Why 05:00:** your first evening ran from 20:00 to past 02:30, and 05:00 is after almost
     anyone's night and before almost anyone's morning.
   - **Explicit days still mean calendar days.** Metrics never use the 05:00 rule: it only picks
     which day to report.
10. **The dogfood script reads the status JSON with `sed`, not `python3` or `jq`.** `jq` isn't on
    macOS 12. `/usr/bin/python3` can raise the developer-tools install dialog on a Mac without
    them. The JSON is our own and pretty-printed, one key per line.
11. **No subagent this session.** Every piece needed a judgement call (what the data meant, the
    fallback's rule, the WAL's numbers). The mechanical parts (the stored titles, the browser
    flags) were smaller than a brief.

## Notes for later sessions

- **The Claude desktop app's title is only "Claude"**, with no conversation in it. The tool
  layer's "preferred for" and tool cards need another source for chat-level detail. It is an
  Electron app, so a deep Accessibility read is out: it would switch the app into its heavy
  accessibility mode, and we never set `AXManualAccessibility`. Candidates for the tool-layer
  session:
  - the app's own local files: read nothing yet, check what is there and whether reading it is
    acceptable;
  - an MCP-side signal from Claude itself (I9);
  - or only time and rhythm per AI app, which works today.
- **You browse in Safari, which stays "page hidden" until a Safari extension exists** (Phase C).
  On the real days Safari was 11 min (14th) and 2 min (15th, to 14:00) of active time, with no
  page detail. The plan already asks whether Safari moves into I4.
- **Windows has no clean flush at shutdown.** I3b's two Windows Update restarts left no
  "stopping" line in the log, so up to one 5 s flush can be lost at a restart or shutdown. The
  `WM_ENDSESSION` / `CTRL_SHUTDOWN_EVENT` path needs a look: a message-only window receives no
  broadcasts, so it probably needs a hidden top-level window.
- **Office's share of the budget is unmeasured.** I3b's workload hour had no Office app in its
  ring, so it made 0 Office COM calls. The next Windows budget needs Word in the ring, and never
  the owner's open instance.
- **A title with a spinner writes an event every second** (found today; not fixed, so it can get
  its own design).
  - While a Claude Code session works in Terminal, the tab's title starts with a spinner glyph
    that alternates every second (`<folder> — ◐ …`, `◑ …`). Each change is new window data,
    so the core closes the event and opens another.
  - Between 13:36 and 14:20, 637 of the 693 events stored were those Terminal windows, about 850
    an hour. That is most of why `kudu.db` grew from 92 KB to 232 KB today.
  - Focus is unaffected, because Terminal's document (its folder) wins. The disk rule
    (100–400 MB a year of raw detail) is not.
  - **Proposal for the next Mac session:** drop spinner and progress glyphs from titles in the
    window rules (the circle quarters ◐◑◒◓, the Braille spinner block U+2800–28FF, `⏳`).
    Titles are stored as read today, edited markers included. Or have the core keep an event
    open when only such characters change. Test it with a fixture of a spinner title.
- **Meetings count as focus** under the window fallback (Zoom "Zoom Meeting", the Teams meeting
  in the employee persona). The calendar's meeting load (I6) is where to take them out.
- **The session poll can still report "unlocked" in the second before a lid-close lock lands.**
  If it does, it ends the lock (not the sleep) early. Nothing is recorded, because the watcher is
  asleep. It never happened on the real day (the poll runs every 30 ticks, and the window is
  1.5 s).
- **The `ubuntu-latest` label moves to Ubuntu 26 from 19 October** (an Actions annotation). Watch
  the lint and Linux jobs' first runs after that.

## For you

1. **Push** `main`. It carries the merge and Part B; the CI change is in it, so CI runs on this
   push. **First fix Actions billing.** The last runs weren't started: "recent account payments
   have failed or your spending limit needs to be increased".
2. **Reinstall Kudu Dev from the new build.** In Terminal, from `~/solo`:
   ```sh
   scripts/install-macos.sh
   ```
   - It builds, signs with the dev certificate, replaces `~/Applications/Kudu Dev.app`, and
     restarts the daemon (`kudu install`). Your data stays.
   - **At the Keychain prompt** ("kudu wants to use your confidential information stored in
     com.yourkudu.kudu.dev"), enter your password and choose **Always Allow**.
   - If `codesign` asks for the "solo dev" key, choose **Always Allow** too.
3. **Check it.** Use the fixed alias:
   ```sh
   alias kudu='"$HOME/Applications/Kudu Dev.app/Contents/MacOS/kudu"'
   kudu status
   ```
   - **`accessibility: granted`.** The certificate is the same, so the grant should survive. If
     it says NOT granted: System Preferences → Security & Privacy → Privacy → Accessibility,
     untick and tick **Kudu Dev**.
   - **`recording: yes`.**
   - **The new watcher line,** with "while awake".
   - **A `disk:` line.** The WAL should now be small.

   Put the alias in `~/.zshrc` to keep it.
4. **From tonight, every night:**
   ```sh
   scripts/dogfood-macos.sh            # or --budget for the 10-minute run too
   ```
   Then add your notes under the new section's "Notes", and commit `docs/dogfood.md`.
