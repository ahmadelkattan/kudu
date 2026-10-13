# solo — build plan, v1 to closed alpha

Status: **I2 done (13 Oct 2026)** — `solo daemon` records the frontmost app, idle, lock, sleep and clock jumps
on the old Mac under launchd, browsers fail closed, 0.038% of one core, 9.2 MB and 0.91 wakeups/s over an
hour; 132 tests, 43 deliberate breakages each caught. Window titles and documents are proven only on
in-process AppKit windows: **Accessibility was never granted**, so the TextEdit/Preview e2e tests wait
for it (`docs/sessions/session_I2_mac_capture.md`). **Next: Ahmad's first real day** (the checklist in
that report), then I3. I1 done (13 Oct): 88 tests, 23/23 breakages caught, the core at 0.052% and 4.9 MB
(`docs/sessions/session_I1_foundations.md`).
`solo` is a codename for the individual sub-brand; rename before launch. Product thesis, segments and
decisions: `claude/INDIVIDUALS_MARKET_SCAN.md` (full doc:
https://claude.ai/code/artifact/9ef41aff-6636-4c28-ba75-52e894d2da40). Every session prompt after I1 is
written **after reading the previous session's report**, so the scope of each session below is the intent,
not the final brief.

**Goal:** a downloadable agent that already does the v1 features on Mac and Windows, proven light and
private on real laptops, used daily by Ahmad and then by a closed alpha of ~20 multi-hat builders.
**No marketing before that.**

**v1 features:** context timeline, work rhythm (including meeting load), open loops, "where was I", weekly
receipts, AI usage mirror, archetype and monthly card, local MCP server. One OS permission (Accessibility on
Mac; none needed on Windows), no screen recording.

**The two promises every session protects, with tests:**
- **Safe:** nothing leaves the laptop by default; the store is encrypted; excluded apps and private windows
  are never recorded; pause, delete, export and wipe always work.
- **Light:** the tracker stays under 1% CPU on average and about 100 MB of memory (internal targets are
  tighter: under 0.5% of one core, 30 MB and 2 wakeups a second for the daemon); AI runs only in batches,
  on power and idle, and nothing heavy stays loaded.

**Machines:**
- **Now → 30 Oct:** the current MacBook Air (2015, Intel Core i5-5350U, 2 cores, 8 GB, macOS 12.7.6). No
  Apple Intelligence on it, so the AI path is the small local model through llama.cpp, which is also the
  Windows path. After 30 Oct this Mac stays the **worst-case test machine** for the budget.
- **From 30 Oct:** the new MacBook Pro. Adds Apple's built-in model as an optional provider (I5b) and the
  newest macOS permission screens.
- **A real Windows laptop** from I3.

**Stack:** Rust workspace with one shared core for both OSes · OS capture in Rust (`objc2` on Mac, the
`windows` crate on Windows) in separate crates the core never depends on · SQLCipher 4.14 bundled with
vendored OpenSSL on every OS, a raw 256-bit key in the OS keychain · **one `solo` binary**: `solo daemon` is
the always-on part, the CLI talks to it over a local socket · a Tauri v2 dashboard (React, TypeScript,
Vite) opened on demand · llama.cpp with a 0.8B–2B model, loaded only for a job · local IPC only (Unix
socket / named pipe), no open TCP port · a Chrome-family extension through native messaging · GitHub
Actions on macOS Intel (`macos-15-intel`) and Apple Silicon (`macos-15`), Windows and Linux. Repo: `~/solo`
→ `github.com/ahmadelkattan/solo` (private). Separate from mpire; no shared code.

---

## Rules every session follows

- **Tests are the deliverable.** Each session ends with tests that can fail and a report in
  `docs/sessions/`: what is proven, what is assumed, what the next session starts with.
- **Mutation check.** `scripts/mutation-check.py` breaks the design on purpose; every session keeps it at
  100% caught and adds mutations for what it builds.
- **Sessions run unattended by default.** They don't stop to ask: they make the reasonable choice, log it
  under "Decisions I made" in the report, and carry on. They install their own tools (Rust, crates, CLIs)
  without asking. Nothing may wait on an OS dialog; a step that needs one (a permission, a keychain prompt)
  is skipped and listed for Ahmad. They never lock, sleep or log out the machine. They stop only when a
  precondition is missing.
- **The answer key** is the synthetic persona weeks (from I1) and Ahmad's labelled real days (from I5).
  Every metric must reproduce the key.
- **Privacy tests are planted:** secret strings typed into excluded apps and private windows must never
  appear in the database or in its file bytes.
- **Budget numbers in every report** that touches the daemon: CI, the old Mac, the new Mac, the Windows
  laptop. A session that makes the agent heavier says by how much and why.
- **Licences:** MIT, Apache-2.0, BSD, ISC, Zlib or unmodified MPL only; every new dependency listed with its
  licence (`cargo-deny` enforces it; one compile-time exception, `unicode-ident`).
- **Parallel subagents** only for disjoint files, at most three; `mechanic-sonnet` for mechanical work; the
  main agent owns the design and reads every diff.
- **No secrets in source.** Out-of-scope work is noted for later, not started.
- **xhigh effort by default**; sessions marked **max** say why.

---

## Phase A — Core and capture

| | session | builds | done when |
|---|---|---|---|
| ✅ I1 | **Foundations** (done 13 Oct, `docs/sessions/session_I1_foundations.md`) | workspace; event model with heartbeat merge (pulse 5 s, jitter 1 s); SQLCipher store with the key in the Keychain; exclusions, redaction (`[email]`, `[number]`), pause, delete, export, wipe and retention in the core; metrics (`docs/METRICS.md`); three persona weeks with independent answer keys and planted traps; `solo-budget`; CI on four targets; 23-mutation check | done: every persona matches its key; no planted secret anywhere, free space and WAL included; unreadable without the key; 100 kills, no lost batch; 0.052% CPU, 4.9 MB. **CI unverified until the push** |
| ✅ I2 | **Mac capture and the daemon** (done 13 Oct, `docs/sessions/session_I2_mac_capture.md`; the TextEdit/Preview e2e tests and the Accessibility share of the budget wait for the grant) | `crates/capture-macos`: frontmost app, focused window title, document path, edited/untitled flags (Accessibility, observers first), idle at 5 min (not during calls/video), lock, sleep, clock jumps; `solo daemon` with a 5 s flush, a socket for the CLI, login item through a LaunchAgent, `Solo Dev.app` signed with a stable self-signed identity; `solo probe`; **browsers fail closed** (app time only, "page hidden") until I4; `docs/MACOS_SIGNALS.md`; budget with wakeups per second; a check that other apps (Chrome, Electron) aren't made heavier; planted e2e scripts. Part 0 fixes I1's CI | live e2e tests pass on the old Mac; daemon under 0.5% of one core, 30 MB, 2 wakeups/s over 60 minutes; no planted browser title stored; Ahmad's real-day checklist written |
| — | **Ahmad's first real day** (after I2) | install, grant Accessibility to `Solo Dev.app`, work normally, lock and sleep once, paste the day's budget and metrics into `docs/dogfood.md` | the next Mac session starts by replaying this day to check the pulse and jitter assumptions |
| I3 | **Windows capture** (Windows laptop) | the same watchers through window-event hooks, UI Automation, last-input time and session lock; Office's saved flag through COM where available; browsers fail closed the same way; a dev installer built by CI; the probe and planted scripts in PowerShell | the same done-when on the Windows laptop, inside the same budget |
| I4 | **Browser extension** (Mac + Windows) | a Chrome/Edge/Brave/Arc extension (Manifest V3) → native messaging host → `solo daemon`: URL, title, domain, private flag from the browser itself; private windows dropped inside the extension; browser pages stop being "hidden" once the extension reports them; Safari noted for Phase C | tab activity lands on both OSes; a private window never does; the extension stays silent when the agent is off |

## Phase B — Understanding and the product

| | session | builds | done when |
|---|---|---|---|
| I5 | **Contexts and the local model** (**max**: this decides the product's accuracy) | context detection (document paths, repo folders, domains, Drive and Docs titles, apps) proposed and confirmed by the user; rules and a cache first; a llama.cpp sidecar with a 0.8B model for unseen titles only, batched on power and idle, unloaded after; a "label my day" tool; the eval | context accuracy on Ahmad's 3 labelled days and on the fixtures recorded as the baseline (the target set from it); model memory released after every job; no AI work on battery below the threshold |
| I5b | **Apple's built-in model** (new Mac, after 30 Oct; small) | a provider using Foundation Models on macOS 26+, falling back to llama.cpp elsewhere; the macOS 27 permission wording; `SMAppService` login item on macOS 13+ | the same eval, no worse; no model download on supported Macs |
| I6 | **Dashboard and rhythm** | a menu-bar/tray popover and the Tauri dashboard: today and week by context, focus heatmap, switches per hour, longest focus block, after-hours time, meeting load from a calendar's private iCal link (no OAuth); the in-app resource meter; the designs from the design track | every number traces to events; closing the dashboard returns memory to the daemon's budget |
| I7 | **Open loops and "where was I"** | unsaved and untitled documents, documents reopened but left, long-open tabs, abandoned AI chats; a resume card per context with "reopen" (files and URLs) | planted loops caught on both OSes; Ahmad rates a real week's loops and the precision is recorded |
| I8 | **Receipts, AI usage mirror, the card** | weekly update and standup per context drafted from facts only, every sentence citing its events; time in Claude, ChatGPT, Cursor and others per context; the archetype and monthly card as an image built from aggregates only | no sentence without evidence; the planted-secret test passes on the card; a weekly receipt Ahmad would actually send |
| I9 | **Local MCP, network log, licence stub** | a read-only stdio MCP server (`rmcp`) for Claude Desktop, Claude Code, Codex and Cursor; the network log page; an allowlist test (the agent run behind a proxy: only update and licence hosts); the offline licence-token check against a test issuer | Claude Desktop answers "what did I do on X last Tuesday" through the tool; the network test passes |

**Alpha gate (end of Phase B):** Ahmad uses it daily for a week on the old Mac, the new Mac and the Windows
laptop, and the budget holds on all three. Then ~20 hand-picked multi-hat builders by personal invite.
**Gate to Phase C:** under budget everywhere, no privacy or performance complaints, alpha users keep it for
three weeks.

## Phase C — Beta readiness (outline; prompts after the alpha)

Signing and notarisation with a Developer ID (replacing the self-signed "solo dev" identity) · auto-update ·
accounts and real licences (Paddle or Lemon Squeezy, signed tokens) · opt-in encrypted sync between Mac and
Windows · an outside security audit · opt-in crash reports · the Safari extension · revisit Apple's
CommonCrypto for SQLCipher on macOS if binary size matters · then the 100–300-user beta, Mac and Windows
together.

---

## How testing works locally

1. **Replay** (anywhere, including cloud sessions): fixture days → store → metrics → compared with the answer
   key. Fast and deterministic; every metric change starts here.
2. **Live probe:** `solo probe` shows events as they arrive. The first check after any capture change.
3. **Planted end-to-end scripts:** AppleScript and PowerShell drive real apps (an untitled doc left unsaved,
   a secret in an excluded app's window, a browser page with a planted title) and assert what the store
   holds.
4. **Budget runs:** `solo-budget` samples the daemon's CPU, memory, wakeups and writes for 1–8 hours of real
   use. The old Mac is the worst case; then the new Mac and the Windows laptop. Numbers go in every report.
5. **Labelled days:** Ahmad labels his own days (about 15 minutes each) → accuracy for contexts, precision
   for open loops. Re-run after every change, like mpire's benchmark.
6. **Dogfooding:** Ahmad runs it all day from I2 on; every annoyance goes in `docs/dogfood.md`.

## What can run at the same time

- **One Claude Code build session on the Mac at a time** (the same Mac runs mpire's sessions; solo needs no
  Docker). **I2 drives the Mac's UI: nothing else on the Mac while it runs.**
- I3 runs on the Windows laptop beside a Mac session. I5's engine work can run in the cloud, its eval on
  the Mac.
- **Design track in parallel** (a design chat, never the repo): menu-bar popover, dashboard, resume card,
  receipt and the shareable card, drawn on fixture data shaped like the real outputs, before I6.

## What only you can do, and when

| before | task |
|---|---|
| ✅ I1 | Repo folder and docs; Rust was already installed |
| I2 | 1. **Push I1** (create the empty private repo `ahmadelkattan/solo` first) so CI runs; if `gh` isn't signed in on the Mac, run `gh auth login` so I2 can read CI. 2. **Create the signing identity**: Keychain Access → Certificate Assistant → Create a Certificate… → name `solo dev`, identity type Self Signed Root, certificate type Code Signing → Create. Then run `cp /bin/ls /tmp/ls-sign && codesign -s "solo dev" -f /tmp/ls-sign` once and choose **Always Allow** at the prompt. 3. **Accessibility** for the app that hosts the session (Terminal, iTerm or Claude): System Preferences → Security & Privacy → Privacy → Accessibility. 4. **Pre-approve Automation** by running each once and clicking OK: `osascript -e 'tell application "System Events" to get name of first process'`, then the same with `"TextEdit"`, `"Preview"`, `"Safari"`, and `"Google Chrome"` if installed (`tell application "TextEdit" to get name`). 5. Save and close your work in TextEdit, Preview and the browsers; don't use the Mac while I2 runs |
| after I2 | Your first real day with the daemon: the checklist in `docs/sessions/session_I2_mac_capture.md` (let codesign use "solo dev" for good, `scripts/install-macos.sh`, grant Accessibility to Solo Dev, lock and sleep once, paste the night's numbers into `docs/dogfood.md`), then push for CI |
| I3 | The Windows laptop: admin rights, Git, Claude Code; note the Windows version |
| I5 | List your real contexts (your master's, mpire, client work and so on) and label 3 working days in the label tool |
| 30 Oct | Set up the new Mac; keep the old one for budget tests |
| alpha | Apple Developer Program ($99/year) for signing and notarisation; a Windows code-signing option before the beta (alpha testers can click through the warning); pick the ~20 alpha testers |

## Rough timing (estimates; mpire's sessions share the Mac and your attention)

I2 this week, then your real day · I3–I4 next week · I5 before 30 Oct · I5b and I6 in the first week of
November · I7–I9 by mid-November · alpha after that.
