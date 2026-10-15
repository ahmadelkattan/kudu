# Kudu (codename solo): build plan, v1 to closed alpha

## Status
- **I4 is done (16 Oct, on `main` on the Mac, not pushed).**
  - **Checks:** 222 tests pass and 101/101 mutations are caught; all six real-browser tests pass.
  - **Title churn:** 2,700 spinner, counter and percentage changes fold into 6 events. Ahmad's real Terminal
    titles go from 4,031 to 55.
  - **The reinstall** now waits for the old daemon, and the install checks the key the way the daemon reads
    it. "Allow" instead of "Always Allow" was the cause of the key failure. The "NOT granted" was a status
    printed too early.
  - **The extension** (`tabs` and `nativeMessaging` only): tab switches land in 48–108 ms; private windows
    and banking pages never land; URLs lose their query, fragment and credentials; it's quiet when the
    daemon is off. There's a 63-tool registry and `kudu tools`.
  - **Daemon budget:** 0.055% of one core, 9.2 MB, 0.87 wakeups a second.
  - **Budget miss:** Chrome went from 1.07% to 1.32% of one core, because each message started the full
    `kudu` binary. **Decision (16 Oct):** a small dedicated host binary plus debouncing, with no held
    connection. That's in I4w.
  - The Windows code isn't compiled yet; that's in I4w.
- **Now on the Mac, in parallel with I4w: I5** (`claude/KUDU_BUILD_I5_CONTEXTS_MODEL_PROMPT.md`). It
  builds the context rules and suggester, activity types, the llama.cpp sidecar, `kudu label` and
  `kudu eval`. Ahmad labels 3 days with it afterwards.
- **Next: I4w on the Windows laptop** (`claude/KUDU_BUILD_I4W_WINDOWS_EXTENSION_PROMPT.md`): compile
  Windows; the light host and debounce; Edge and Chrome registration and live tests; a clean flush at
  shutdown; Office's budget share.
- Safari is I4b on the new Mac (it needs Xcode and an Apple Developer ID).
- **Browser data until 30 Oct comes from the Windows laptop's Edge (after I4w).** Chrome 150 was the last
  version for macOS 12, and current Chrome won't install on the old Mac (found 16 Oct). The old Mac stays on
  Safari ("page hidden") until the new Mac. **Firefox does run there**, so I4f (after I4w) brings the
  extension to Firefox and Ahmad's own days get web pages before 30 Oct.
- **I2b is done (16 Oct): `win/i3b` is merged into `main` on the Mac**, not pushed yet. Commits: the CI
  patch `bbd671f`, the merge `eb5be6d`, the fixes `14f59e5`.
  - **Checks:** 183 tests pass and 75/75 mutations are caught. Budget: 0.040% of one core, 9.1 MB, 0.90
    wakeups a second.
  - **Sleep was recorded all along.** The "0:00" came from asking for the wrong day; the 14th shows 2 h 14 m
    asleep.
    - On a lid close, macOS sends sleep first and lock 1.5 s later; both orders are now tested.
    - `kudu status` now tells a sleep gap from a late timer.
    - A missed wake now ends at the next unlock.
  - **Pulse and jitter hold on real data:** ticks every 1.0007 s, and one 6.7 s gap after a 5-hour sleep.
  - **Focus without a document** now counts the same app and the same title, with the same 120 s rule.
    Real days went from 0 focus blocks to 2 and 4.
  - **The WAL stays under 512 KB**, and `kudu status` shows disk use.
  - `scripts/dogfood-macos.sh` treats a day as ending at 05:00. The alias is fixed.
  - **New finding (for I4's Part 0):** Claude Code's spinner in the Terminal tab title changes every second,
    which stored about 850 events an hour (`kudu.db` went from 92 KB to 232 KB in a day). Title churn needs
    normalising: strip spinner glyphs and fold title-only changes within the same app and document.
  - **CI is blocked by GitHub billing** ("recent account payments have failed or your spending limit needs
    to be increased"). Fix it, then push `main`.
- **I3b is done (15–16 Oct) on `win/i3b`**, which includes I3.
  - All ten Windows e2e tests pass, with app switches landing in 0–11 ms.
  - Budget under a real workload (443 switches, typing, Edge open): 0.031% of one core, 13.7 MB working
    set, 5.5 context switches a second.
  - Edge isn't made heavier, and its accessibility mode stayed off.
  - **A real bug was fixed:** `kudu install` hung any script capturing its output, because the supervisor
    inherited the pipe.
  - **Kudu Dev runs on the Windows laptop for the owner's normal use.** It survived two Windows Update
    reboots through its login item.
  - **Open:** there's no clean flush at Windows shutdown (up to about 5 s lost), and Office's share of the
    budget is unmeasured.
  - The remote real-day check is `scripts\realday-windows.ps1 -Day YYYY-MM-DD`; it prints totals only.
- **Real day 1 on the Mac (14–15 Oct), from `docs/dogfood.md`:**
  - **Budget, live, end of day:** 0.053% of one core, 6.6 MB, 0.96 wakeups a second. Passes the targets
    and the promise.
  - **Lock works:** three locked stretches were recorded.
  - **Disk:** `kudu.db` is 92 KB after the first day; the WAL is 3.9 MB, as expected.
  - **Sleep is unverified:** "asleep" is 0:00, but the watcher's longest tick gap was 2 h 14 m. Check
    whether a sleep went unrecorded.
  - **Findings for the next Mac session (I2b) and for I5–I8:**
    1. **Focus blocks need a document**, so 66 minutes in the Claude app counted as no focus at all. Apps
       without documents (chat apps) need a fallback to the app or the context.
    2. **The Claude desktop app's window title is just "Claude"**, with no conversation title. The tool
       layer's "preferred for" and tool cards need another source for chat-level detail. Claude is an
       Electron app, so a deep Accessibility read is off the table.
    3. **Ahmad's browser is Safari**, which stays "page hidden" until the Safari extension, now planned for
       Phase C. Consider moving Safari into I4.
    4. Terminal reports its working folder as the document, which works as a project signal. AnyDesk shows
       up as an app.
- **I3 is done on `win/i3` (15 Oct; not merged).**
  - `crates/watcher` is shared with the Mac. `crates/capture-windows`: foreground app with no injection or
    hooks, captions, Office documents through COM, idle, lock, sleep.
  - Named pipe (you and SYSTEM only), key in Credential Manager, a supervised per-user login item.
  - 161 tests pass and 56/56 Windows mutations are caught; clippy, fmt and `cargo deny` are clean.
  - Crash recovery took about 1.5 s with 3.8 s lost. All 12 Office document states were read correctly.
  - Budget, idle hour: 0.016% of one core, 13.6 MB working set, 3.3 context switches a second.
  - **Gaps:**
    - UI tests 1–5 were skipped because the OLED-care screen saver held the screen.
    - The budget hour had no workload.
    - Kudu was wiped at the end.
    - The CI change is a patch (`docs/sessions/session_I3_ci_workflow.patch`), because the token lacks the
      workflow scope.
  - **Next:**
    - **I2b on the Mac** (`claude/KUDU_BUILD_I2B_MAC_MERGE_FIXES_PROMPT.md`): verify and merge `win/i3b` (which holds I3 too),
      then fix what real day 1 showed (sleep, focus without a document, WAL size, a nightly dogfood
      script, the alias). It replaces M1.
    - **I3b on the laptop:** `claude/KUDU_BUILD_I3B_WINDOWS_UI_PROMPT.md`.
- **R1 is done (14 Oct).**
  - Every name now comes from `crates/brand`. Two repo-wide scans keep it that way.
  - `kudu install` migrates an old Solo Dev install safely; a failure at each of its 14 steps was
    injected and tested.
  - 155 tests pass, and all 53 deliberate breakages are caught.
  - The budget is unchanged: 0.036% of one core, 9.1 MB and 0.94 wakeups a second over 30 minutes.
  - Its Part 0 also fixed I2's Windows build error (`9accd20`), which the Windows laptop hit too.
  - Report: `docs/sessions/session_R1_kudu_rename.md`.
- **The Windows laptop is set up (14 Oct)**, and Remote Control works.
  - Toolchain: Rust 1.99, MSVC, Strawberry Perl and NASM.
  - The core tests pass (59). `cargo build --workspace` failed only on I2's CLI error, which R1 fixed.
- **I2 is done (13 Oct).**
  - The daemon records the frontmost app, idle, lock, sleep and clock jumps under launchd, and browsers
    fail closed.
  - It used 0.038% of one core, 9.2 MB and 0.91 wakeups a second.
  - Window titles and documents still wait for the Accessibility grant
    (`docs/sessions/session_I2_mac_capture.md`).
- **I1 is done (13 Oct).** 88 tests; the core runs at 0.052% of one core and 4.9 MB.
- **Next:**
  1. Push R1 and the `claude/` docs.
  2. **I3** on the Windows laptop (`claude/KUDU_BUILD_I3_WINDOWS_CAPTURE_PROMPT.md`).
  3. At the same time, Ahmad's first real day on Kudu Dev (the checklist in R1's report).

**The product is Kudu (yourkudu.com), named on 14 Oct.** The GitHub repo is `kudu` (renamed 14 Oct); the Mac folder stays `~/solo`.
After R1, everything a person sees or a machine keeps says Kudu.

Product thesis, segments and decisions are in `claude/INDIVIDUALS_MARKET_SCAN.md` (full doc:
https://claude.ai/code/artifact/9ef41aff-6636-4c28-ba75-52e894d2da40).

Every session prompt after I1 is written **after reading the previous session's report**. So the scope of
each session below is the intent, not the final brief.

## Goal and v1
**Goal:** a downloadable agent that already does the v1 features on Mac and Windows, proven light and
private on real laptops. Ahmad uses it daily, then a closed alpha of about 20 multi-hat builders does.
**No marketing before that.**

**v1 features:**
- context timeline;
- work rhythm, including meeting load;
- open loops;
- "where was I";
- weekly receipts;
- AI usage mirror;
- archetype and monthly card;
- local MCP server;
- **the layer above all your tools** (`claude/KUDU_TOOL_LAYER.md`): your stack, "preferred for", tool
  cards, the "Start with Kudu" launcher, next-step chips, work threads, sprawl stats.

**The three things Kudu sells:** safe, light, and above all your tools.

It needs one OS permission (Accessibility on Mac; none on Windows) and no screen recording.

**The two promises every session protects, with tests:**
- **Safe:**
  - nothing leaves the laptop by default;
  - the store is encrypted;
  - excluded apps and private windows are never recorded;
  - pause, delete, export and wipe always work.
- **Light:**
  - the tracker stays under 1% CPU on average and about 100 MB of memory;
  - the internal targets for the daemon are tighter: under 0.5% of one core, 30 MB and 2 wakeups a second;
  - AI runs only in batches, on power and idle, and nothing heavy stays loaded;
  - **disk stays small (decided 15 Oct):**
    - detailed events are kept for a set period (proposed 90 days), then rolled up into daily summaries
      per app, document, site and context, and the space is reclaimed;
    - years of history should fit in a few MB, and raw detail in roughly 100–400 MB a year at most;
    - the resource meter shows Kudu's disk use next to CPU and memory;
    - measure it on real days from now on (`du -sh` of the data folder in `dogfood.md`).

## Machines
- **Now to 30 Oct:** the current MacBook Air (2015, Intel Core i5-5350U, 2 cores, 8 GB, macOS 12.7.6).
  - It has no Apple Intelligence, so the AI path is the small local model through llama.cpp. That is also
    the Windows path.
  - After 30 Oct this Mac stays the **worst-case test machine** for the budget.
- **From 30 Oct:** the new MacBook Pro. It adds Apple's built-in model as an optional provider (I5b) and the
  newest macOS permission screens.
- **A real Windows laptop (x64) from I3.** It's Ahmad's father's, in another city, and he's fine with Kudu running on it.
  - Windows 11 Home 26H2 (build 26300), Intel Core Ultra 9 285H (it has an NPU), 31 GB, Office installed
    (Word, Excel, PowerPoint). Set up on 14 Oct.
  - It's a fast machine, so its budget numbers flatter us. The worst case on Windows still needs an older PC
    or a CPU-limited VM.
  - Sessions run on it through Claude Code Remote Control, on Ahmad's account. The person there does the
    one-time setup and keeps it awake during sessions.
  - CI already builds and tests Windows on every push, so the laptop is needed only for live capture, the
    planted tests and budget runs.
  - Batch its sessions, for example overnight.
  - From 30 Oct, a Windows 11 VM on the new Mac (ARM) can handle quick checks. The x64 laptop stays the
    reference for the budget.

## Stack
- A Rust workspace with one shared core for both OSes.
- OS capture in Rust (`objc2` on Mac, the `windows` crate on Windows), in separate crates the core never
  depends on.
- SQLCipher 4.14, bundled with vendored OpenSSL on every OS. A raw 256-bit key lives in the OS keychain.
- **One `kudu` binary** (still `solo` until R1). `kudu daemon` is the always-on part, and the CLI talks to it
  over a local socket.
- A Tauri v2 dashboard (React, TypeScript, Vite), opened on demand.
- llama.cpp with a 0.8B–2B model, loaded only for a job.
- Local IPC only (Unix socket or named pipe), no open TCP port.
- A Chrome-family extension, through native messaging.
- GitHub Actions on macOS Intel (`macos-15-intel`), Apple Silicon (`macos-15`), Windows and Linux.

The repo is `~/solo` on the Mac and `C:\dev\kudu` on the Windows laptop, pushed to `github.com/ahmadelkattan/kudu` (private; renamed from `solo` on 14 Oct, and GitHub redirects the old name). It's separate from mpire, with no
shared code.

---

## Rules every session follows

- **Tests are the deliverable.** Each session ends with tests that can fail and a report in
  `docs/sessions/`: what is proven, what is assumed, and what the next session starts with.
- **Mutation check.** `scripts/mutation-check.py` breaks the design on purpose. Every session keeps it at
  100% caught and adds mutations for what it builds.
- **Sessions run unattended by default.**
  - They don't stop to ask. They make the reasonable choice, log it under "Decisions I made" in the report,
    and carry on.
  - They install their own tools (Rust, crates, CLIs) without asking.
  - Nothing may wait on an OS dialog. A step that needs one (a permission, a keychain prompt) is skipped
    and listed for Ahmad.
  - They never lock, sleep or log out the machine.
  - They stop only when a precondition is missing.
- **The answer key** is the synthetic persona weeks (from I1) plus Ahmad's labelled real days (from I5).
  Every metric must reproduce the key.
- **Privacy tests are planted:** secret strings typed into excluded apps and private windows must never
  appear in the database or in its file bytes.
- **Budget numbers in every report** that touches the daemon: CI, the old Mac, the new Mac and the Windows
  laptop. A session that makes the agent heavier says by how much and why.
- **Licences:** MIT, Apache-2.0, BSD, ISC, Zlib or unmodified MPL only. Every new dependency is listed with
  its licence. `cargo-deny` enforces this, with one compile-time exception, `unicode-ident`.
- **Parallel subagents** only for disjoint files, at most three. `mechanic-sonnet` does mechanical work; the
  main agent owns the design and reads every diff.
- **Names in one place.** Every name the product leaves on a machine or shows a person comes from
  `crates/brand` (from R1 on), and a test enforces it.
- **Sessions don't edit `claude/`.** Ahmad keeps those docs. The status here is updated from each report.
- **Pushing:**
  - Mac sessions don't push; Ahmad pushes.
  - Sessions on the remote Windows laptop push only to a `win/<session>` branch, never to `main`. Ahmad
    merges.
- **The Windows laptop (Ahmad's father's):**
  - Sessions never change, move or close his files or windows. They use their own temp files and
    temp browser profiles.
  - UI tests start only when the laptop is idle.
  - Kudu Dev stays installed and running there after each session; his normal use is the Windows real-day
    data.
  - Committed files never contain his window titles or file names.
  - **One session at a time:** the Desktop shortcut runs `claude remote-control --capacity 1`, so a
    second session can't start until the first has ended.
- **No tiers yet.** What's free and what's paid is on hold until Ahmad revisits it. Sessions build every
  feature ungated and never hard-code tier limits, history caps or a "Pro" label. The I9 licence stub
  only checks that a token is valid.
- **No secrets in source.** Out-of-scope work is noted for later, not started.
- **xhigh effort by default.** Sessions marked **max** say why.

---

## Phase A — Core and capture

| | session | builds | done when |
|---|---|---|---|
| ✅ I1 | **Foundations** (done 13 Oct, `docs/sessions/session_I1_foundations.md`) | workspace; event model with heartbeat merge (pulse 5 s, jitter 1 s); SQLCipher store with the key in the Keychain; exclusions, redaction (`[email]`, `[number]`), pause, delete, export, wipe and retention in the core; metrics (`docs/METRICS.md`); three persona weeks with independent answer keys and planted traps; the budget harness; CI on four targets; 23-mutation check | every persona matches its key; no planted secret anywhere, free space and WAL included; unreadable without the key; 100 kills, no lost batch; 0.052% CPU, 4.9 MB |
| ✅ I2 | **Mac capture and the daemon** (done 13 Oct, `docs/sessions/session_I2_mac_capture.md`; the TextEdit/Preview e2e tests and the Accessibility share of the budget wait for the grant) | `crates/capture-macos`: frontmost app, focused window title, document path, edited/untitled flags (Accessibility, observers first), idle at 5 min (not during calls/video), lock, sleep, clock jumps; the daemon with a 5 s flush, a socket for the CLI, login item through a LaunchAgent, a dev app signed with a stable self-signed identity; probe; **browsers fail closed** (app time only, "page hidden") until I4; `docs/MACOS_SIGNALS.md`; budget with wakeups per second; a check that other apps aren't made heavier; planted e2e scripts. Part 0 fixed I1's Windows CI step | daemon under 0.5% of one core, 30 MB, 2 wakeups/s over 60 minutes; no planted browser title stored; real-day checklist written |
| ✅ R1 | **Rename to Kudu** (done 14 Oct, `docs/sessions/session_R1_kudu_rename.md`) | `crates/brand` with every name (dev and release); crates and binary renamed to `kudu`; scripts, plist, CI and docs switched; `kudu install` migrates an existing Solo Dev install (agent, data, Keychain key) without losing data; `docs/BRAND.md`; Part 0 reads CI | no name outside the brand module and no `solo` left anywhere a person or machine sees it (tests); migration safe at every step; everything from I1 and I2 still passes; budget unchanged |
| ✅ I2b | **Merge Windows and fix real day 1** (done 16 Oct, `docs/sessions/session_I2b_mac_merge_fixes.md`) | `win/i3b` merged; sleep order, the focus fallback, the WAL size, the dogfood script | 183 tests, 75/75 mutations; budget unchanged |
| — | **Ahmad's first real day** (after R1) | `kudu install`, grant Accessibility to **Kudu Dev**, work normally, lock and sleep once, paste the day's budget and metrics into `docs/dogfood.md`; then the e2e tests that need the grant | the next Mac session starts by replaying this day to check the pulse and jitter assumptions |
| ✅ I3 | **Windows capture** (done 15 Oct on `win/i3`; UI tests 1–5 left for I3b; `claude/KUDU_BUILD_I3_WINDOWS_CAPTURE_PROMPT.md`; the remote Windows laptop through Remote Control; pushes to `win/i3`) | the same watchers through window-event hooks, UI Automation, last-input time and session lock; Office's saved flag through COM where available; browsers fail closed the same way; a named pipe and the key in Credential Manager, both named by `crates/brand`; a dev installer built by CI; the probe and planted scripts in PowerShell | the same done-when on the Windows laptop, inside the same budget |
| ✅ I3b | **Windows UI tests and a real budget hour** (done 16 Oct on `win/i3b`, `docs/sessions/session_I3b_windows_ui.md`) (`claude/KUDU_BUILD_I3B_WINDOWS_UI_PROMPT.md`; screen saver off) | rerun tests 1–5 with the screen awake; the 60-minute budget with the workload; test 10 under load; Kudu Dev left installed for Ahmad's father's normal use | tests 1–5 pass; budget inside targets under load; `kudu status` healthy at the end |
| ✅ I4 | **Browser extension** (done 16 Oct, `docs/sessions/session_I4_browser_extension.md`; `claude/KUDU_BUILD_I4_BROWSER_EXTENSION_PROMPT.md`; Mac; Chrome, Edge, Brave, Arc) | Part 0: title churn (spinners, unread counters) normalised in the core. A Manifest V3 extension → native-messaging host → the daemon: active tab's URL, title, domain and private flag, event-driven; private windows and excluded domains dropped inside the extension and again in the core; the join replaces "page hidden"; host manifests written by `kudu install` (Mac live, Windows unit-tested); the **tool registry** and `kudu tools` | tab events land in under 2 s; private and excluded pages never land, raw bytes included; the extension is quiet when the daemon is off; budget holds |
| I4w | **The extension on Windows** (`claude/KUDU_BUILD_I4W_WINDOWS_EXTENSION_PROMPT.md`; the Windows laptop) | compile and test I4's Windows code; a small `kudu-host` binary and debouncing (fixes I4's browser-CPU miss); host registration for Edge and Chrome; I4's live tests in PowerShell; a clean flush at Windows shutdown; Office's budget share | the browser overhead within noise; the same done-when on Windows; no loss at a restart |
| I4f | **Firefox** (`claude/KUDU_BUILD_I4F_FIREFOX_PROMPT.md`; the Mac, after I4w is merged) | a Firefox manifest from the same code (event page, gecko id), the Mozilla native-messaging host on Mac and Windows, unlisted signing through Mozilla (keys from the environment), I4's live tests in Firefox | the same done-when in Firefox; Ahmad's own Firefox reports tabs |
| I4b | **Safari** (the new Mac, after 30 Oct and the Apple Developer enrolment) | a Safari Web Extension in an app wrapper built with Xcode, sharing I4's code | the same done-when in Safari; Ahmad switches back to Safari |

## Phase B — Understanding and the product

| | session | builds | done when |
|---|---|---|---|
| I5 | **Contexts and the local model** (**max**: this decides the product's accuracy; `claude/KUDU_BUILD_I5_CONTEXTS_MODEL_PROMPT.md`; the Mac, in parallel with I4w) | context detection (document paths, repo folders, domains, Drive and Docs titles, apps), proposed and confirmed by the user; rules and a cache first; a llama.cpp sidecar with a 0.8B model for unseen titles only, batched on power and idle, unloaded after; an **activity type** (coding, writing, analysis, design, communication, research, planning) next to each context; a "label my day" tool for both; the eval | context accuracy on Ahmad's 3 labelled days and on the fixtures recorded as the baseline (the target is set from it); model memory released after every job; no AI work on battery below the threshold |
| I5b | **Apple's built-in model** (new Mac, after 30 Oct; small) | a provider using Foundation Models on macOS 26+, falling back to llama.cpp elsewhere; the macOS 27 permission wording; `SMAppService` login item on macOS 13+ | the same eval, no worse; no model download on supported Macs |
| I6 | **Dashboard and rhythm** | a menu-bar/tray popover and the Tauri dashboard: today and week by context, focus heatmap, switches per hour, longest focus block, after-hours time, meeting load from a calendar's private iCal link (no OAuth); the in-app resource meter; the **Your stack** page and **tool cards**; the designs from the design track | every number traces to events; closing the dashboard returns memory to the daemon's budget |
| I7 | **Open loops and "where was I"** | unsaved and untitled documents, documents reopened but left, long-open tabs, abandoned AI chats; a resume card per context and per tool with "reopen" (files and URLs); **work threads**: one piece of work linked across tools, and where it stopped | planted loops caught on both OSes; Ahmad rates a real week's loops and the precision is recorded |
| I8 | **Receipts, AI usage mirror, the card** | weekly update and standup per context, drafted from facts only, every sentence citing its events; the AI mirror as a **"preferred for"** matrix (tool × context × activity type); **next-step chips** from learned sequences (quiet, in the popover); the archetype and monthly card as an image built from aggregates only, with sprawl stats (apps and AI tools used, new, abandoned) | no sentence without evidence; the planted-secret test passes on the card; a weekly receipt Ahmad would actually send |
| I6b | **"Start with Kudu" launcher** (`KUDU_TOOL_LAYER.md`) | a hotkey and popover box: type the task, get where you usually start that kind of work (from your own history), open it; jump back to any recent work | suggestions match Ahmad's labelled history; the launcher opens in under 150 ms and adds nothing to the daemon's budget |
| I9 | **Local MCP, network log, licence stub** | a read-only stdio MCP server (`rmcp`, named `kudu`) for Claude Desktop, Claude Code, Codex and Cursor, including the stack, work threads and "where did I stop"; the network log page; an allowlist test (the agent run behind a proxy: only update and licence hosts); the offline licence-token check against a test issuer | Claude Desktop answers "what did I do on X last Tuesday" through the tool; the network test passes |

**Alpha gate (end of Phase B plus packaging):**
- Ahmad uses it daily on the old Mac, and on the new Mac from 30 Oct.
- Windows gets one of two:
  - the laptop runs it through at least a week of Ahmad's father's normal use (from I3 on), with the
    budget and metrics read remotely;
  - or the Windows VM runs it daily, plus one 8-hour budget day on the laptop.
- The budget holds on every machine.
- Then about 20 hand-picked multi-hat builders join, by personal invite.

**Gate to Phase C:** under budget everywhere, no privacy or performance complaints, and alpha users keep it
for three weeks.

## Phase C — Beta readiness (outline; prompts after the alpha)

Signing, notarisation, the installer and auto-update move up to the week before the alpha (see "Pace and
lanes"). Phase C keeps:
- accounts and real licences (Paddle or Lemon Squeezy, signed tokens);
- opt-in encrypted sync between Mac and Windows;
- an outside security audit;
- opt-in crash reports;
- the Safari extension;
- revisiting Apple's CommonCrypto for SQLCipher on macOS, if binary size matters;
- then the 100–300-user beta, Mac and Windows together.

---

## How testing works locally

1. **Replay** runs anywhere, including cloud sessions: fixture days → store → metrics → compared with the
   answer key. It's fast and deterministic, and every metric change starts here.
2. **Live probe:** `kudu probe` shows events as they arrive. It's the first check after any capture change.
3. **Planted end-to-end scripts:** AppleScript and PowerShell drive real apps and assert what the store
   holds. Examples: an untitled doc left unsaved, a secret in an excluded app's window, a browser page with
   a planted title.
4. **Budget runs:** `kudu-budget` samples the daemon's CPU, memory, wakeups and writes for 1–8 hours of real
   use. The old Mac is the worst case, then the new Mac and the Windows laptop. Numbers go in every report.
5. **Labelled days:** Ahmad labels his own days, about 15 minutes each. That gives accuracy for contexts and
   precision for open loops. Re-run after every change, like mpire's benchmark.
6. **Dogfooding:** Ahmad runs it all day from his first real day on. Every annoyance goes in
   `docs/dogfood.md`.

## Pace and lanes (8–10 sessions a week)

Real days are the bottleneck, not sessions. I5 needs about three labelled days of your own work, so the
daemon runs from your first real day on, and the extension from I4 on. Expect about one fix-up session for
every three planned (I2b and so on).

**Three lanes run side by side:**
- **The Mac lane**, one session at a time, shared with mpire. The end-to-end parts of sessions need the
  Mac's screen to themselves.
- **The Windows laptop lane.** It's remote, so its sessions are batched for when the laptop is free,
  plugged in and awake.
- **The cloud lane:** anything testable on fixtures, such as context logic, receipts and the MCP server.

Everything that doesn't need the Mac's screen goes to the other two lanes.

| week | Mac | Windows laptop | cloud | design chat | you |
|---|---|---|---|---|---|
| 13–19 Oct | ✅ I2 → R1 rename → your first real day → I2b (replay that day and fix what it shows) → I4, Mac side | I3 → I4, Windows side | CI fixes if any | D1, in Kudu's name: menu-bar popover, dashboard, resume card, receipt, shareable card | buy yourkudu.com; push after each session; daemon on all day from your real day; Apple Developer enrolment |
| 20–26 Oct | I5 eval on your labelled days → I6 dashboard → I7 open loops | Windows checks of I6–I7; one 8-hour budget day | I5 engine (contexts and llama.cpp on fixtures), I8 receipts on fixtures, I9 MCP server and licence stub | follow-ups from D1 | label 3 days by 20 Oct; rate a week of open loops |
| 27 Oct–2 Nov | alpha packaging: signing, notarisation, installer, auto-update, first-run onboarding (release names from `crates/brand`). **30 Oct:** I5b on the new Mac | Windows installer and signing | — | — | daily use on all three machines from 30 Oct; invite the alpha |

**Alpha: the first week of November.** Signing, notarisation, auto-update and the installer move up from
Phase C, because the alpha needs them. Accounts, payments, sync and the outside audit stay for the beta.

## Naming

**The name is Kudu, at yourkudu.com, chosen 14 Oct.**
- The company name doesn't matter here: it can be anything, for example mpireapp, with mpire and Kudu as its
  products.
- R1 puts every name in `crates/brand` and `docs/BRAND.md`.

**Names that land on machines and accounts.** These are costly to change once the alpha is installed.

| name | dev | release |
|---|---|---|
| display name | Kudu Dev | Kudu |
| bundle id, Keychain service, LaunchAgent label | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` |
| data folder | `~/Library/Application Support/Kudu Dev`, `%APPDATA%\Kudu Dev` | `…/Kudu` |
| binary, env-var prefix | `kudu`, `KUDU_` | same |
| native-messaging host (I4) | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` |
| MCP server (I9) | `kudu-dev` | `kudu` |

The GitHub repo is now `kudu`, and GitHub redirects the old name. The Mac folder `~/solo` keeps the codename.

**Light check (14 Oct).** This is not a full clearance; Ahmad chose to keep it light.
- **US trademarks:** 106 KUDU marks, almost all for food, clothing, knives and the Saudi Kudu restaurant
  chain.
  - The one live software mark is KUDU International's, for college-level educational software (Reg
    6192735).
  - Their broader 2017 application for general software was refused and abandoned.
  - No mark covers productivity or general software.
- **Closest product:** Kudu by Advent Development (usekudu.com), a free system-cleaner for Mac, Windows and
  Linux. It does a different job, but it shows up in "Kudu desktop app" searches.
- **Search crowding:** Apache Kudu (a big-data storage engine), Microsoft's Kudu (an Azure deployment tool),
  and a children's AI chat app on iOS.
- **Free:** npm `yourkudu` and GitHub `yourkudu` (probably; both returned not found).

**Why not Otus:** OTUS LLC holds the identical US mark for SaaS that sells "AI insights" (see
`claude/NAME_CLEARANCE_OTUS.md`).

## What only you can do, and when

| before | task |
|---|---|
| ✅ I1 | Repo folder and docs. Rust was already installed |
| ✅ I2 | Push I1, the signing identity, Accessibility for the session's host app, Automation approvals |
| now | 1. ✅ **yourkudu.com bought** (14 Oct). Grab `@yourkudu` on X and Instagram and a `yourkudu` GitHub org if you want them. 2. **Push I2** so CI runs. 3. **Apple Developer Program** ($99/year), for notarised builds for the alpha: enrol now, since approval can take a day or two. 4. **Start the design chat (D1)** with the name Kudu |
| R1 | Nothing: leave any running Solo Dev as it is. Don't run an mpire session at the same time, so the budget smoke stays clean |
| after R1 | Your first real day: the checklist in `docs/sessions/session_R1_kudu_rename.md` (`kudu install` migrates Solo Dev if you installed it; grant Accessibility to **Kudu Dev**; lock and sleep once; paste the night's numbers into `docs/dogfood.md`; push) |
| I3 | **You:** push R1. Create a fine-grained GitHub token: only `ahmadelkattan/kudu`; Contents read and write, Workflows read and write (I3 changes CI), Actions read; 60-day expiry. Send it and `claude/KUDU_WINDOWS_SETUP.bat` to the person at the laptop. **First, Smart App Control must be off** (Windows Security → App & browser control → Smart App Control settings → Off; the owner's call). It blocks the .bat and every unsigned build compiled on the laptop. After the April 2026 update (KB5083769) it can be turned back on later. **He double-clicks the file once** (from his own Windows account, which must be an admin), clicks Yes at the Windows prompt, and pastes the token when it asks. It installs Build Tools (C++), Strawberry Perl, NASM, Git, GitHub CLI, Rust and Claude Code; turns on long paths; stops sleep on power; clones to `C:\dev\kudu`; puts "Start Kudu session" on the Desktop; and copies a report for you (Windows version, CPU, RAM, Office, what's missing). Then he answers y twice in the window that starts Claude. It's kept outside the repo because R1's name test scans scripts. **Before each session:** plugged in, unlocked, "Start Kudu session" running, his work saved, and the laptop not used until you say it's done |
| 20 Oct | List your real contexts (your master's, mpire, client work and so on), and label 3 working days in the label tool |
| 30 Oct | Set up the new Mac. Keep the old one for budget tests |
| alpha | **Windows code signing is required**, for example Azure Trusted Signing. Windows 11 PCs with Smart App Control on block unsigned apps outright, with no click-through. Pick the ~20 alpha testers. Before then, a short trademark check by a lawyer, EU first |
