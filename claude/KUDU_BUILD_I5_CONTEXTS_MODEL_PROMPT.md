# Kudu — build session I5: contexts, activity types and the local model (max effort)

## Context
Kudu is a local agent that understands how a person works across every app on their laptop. It has three
selling points:
- **Safe:** nothing leaves the laptop by default.
- **Light:** the always-on part costs close to nothing.
- **Above all your tools:** see `claude/KUDU_TOOL_LAYER.md`.

**Done, on `main`:**
- I1, the core;
- I2, Mac capture;
- R1, the brand;
- I3 and I3b, Windows capture;
- I2b, the real-day fixes;
- I4, the browser extension, title churn and the tool registry.

Kudu Dev has recorded Ahmad's real days on this Mac since 14 Oct: apps, window titles, documents and folders.
Browsers are "page hidden" here until Firefox (I4f).

**I5 is the session that decides Kudu's accuracy.** Every feature is organised by **context** (the parts of
a person's life: day job, side project, course, client), and the tool layer needs an **activity type** for
each stretch of work (coding, writing, analysis…). I5 builds:
- both classifiers;
- the "label my day" tool Ahmad uses to make the answer key;
- the eval.

**Another session (I4w) runs at the same time on `win/i4w`.** It works on the extension, the native host,
and the Windows daemon's shutdown handling. Keep your changes to shared files (`proto.rs`, the daemon's
request handling, the CLI's command list) small and additive, so merging is easy.

## Running unattended
- **Don't stop to ask.** Log decisions under "Decisions I made".
- **Nothing may wait on a dialog.**
- **Never lock, sleep or log out.**
- **Don't reinstall, restart or stop Ahmad's Kudu Dev.**
  - You may **read** his real data through the CLI over IPC, to dry-run the classifiers.
  - Don't write labels or contexts into his store: he confirms them himself with the tools you build.
- Don't push.
- Stop only if `claude/` is missing.

## Read first
- `claude/SOLO_BUILD_PLAN.md`, `claude/KUDU_TOOL_LAYER.md`, `claude/INDIVIDUALS_MARKET_SCAN.md` (segments,
  modes)
- `docs/EVENTS.md`, `docs/METRICS.md` (the per-context mapping table from I1)
- `docs/sessions/session_I4_browser_extension.md` (the tool registry and title normalisation)
- `crates/fixtures`: the persona weeks know their true contexts

## Decisions already made (don't reopen them)
1. **Rules first, the model last.**
   - Most work is classified by deterministic rules plus a cache:
     - document path prefixes (folders and git repos, with the repo's remote as a stable id);
     - domains and URL path prefixes (for example `github.com/<org>/<repo>`, a course portal);
     - app ids and registry categories;
     - title keywords the user confirmed.
   - **The small model only sees what the rules can't place**, and its answers become cached rules once
     confirmed.
2. **Contexts are proposed, never imposed.**
   - Kudu suggests contexts from clusters of signals: folders, repos, domains and the time spent on each.
   - The user confirms, renames, merges or rejects them. Until confirmed, nothing is labelled.
   - Each context gets an optional mode (job, side project, course, client) for later features.
3. **Activity type** is one of: coding, writing, analysis, design, communication, meetings, research,
   planning, learning, admin, other.
   - It comes from the app, the registry category, the document type and the domain first, and the model
     for the ambiguous rest.
   - It's stored per stretch, next to the context.
4. **The model:**
   - a small, permissively licensed instruct model (Apache-2.0 or MIT, 2B parameters or fewer, GGUF,
     quantised), run through **llama.cpp as a separate sidecar process**;
   - the process starts for a batch job and exits after it, so its memory always comes back;
   - pin the exact file by SHA-256, and record the model's licence in the report;
   - **the sidecar never has network access.**
5. **When the model runs:**
   - only in batches, only on power and when the user is idle, and never on battery below a threshold you
     set;
   - a day's unseen titles must classify in under 2 minutes on this 2015 Mac;
   - measure peak memory and duration.
6. **The model download** is the one new network call.
   - It happens on first use, from a fixed URL, and is checked against the pinned SHA-256.
   - It's documented as an allowed network call (I9's network log will show it).
   - It's optional: rules work without the model.
7. **Where it runs:** classification runs outside the daemon's hot path, as a batch job the daemon triggers
   when idle and on power, or that the CLI runs. Results go through the daemon, the single writer. The
   daemon's budget must not change.
8. **Privacy:**
   - titles and paths go to the model only on this machine;
   - prompts and outputs are never logged in plain text outside the encrypted store;
   - labels and confirmed rules live in the encrypted store;
   - export and wipe cover them.

## What to build
1. **The classifiers:** the context rules engine with its cache, the context suggester, the activity-type
   classifier and the model sidecar. They run on Mac and Windows; Windows is checked through tests and CI.
2. **CLI:**
   - `kudu contexts suggest` (ranked proposals with evidence: top folders, repos, domains, time);
   - `kudu contexts confirm | rename | merge | reject`;
   - `kudu contexts rules` (list and edit);
   - `kudu classify --day YYYY-MM-DD` (run now and show the result).
3. **The "label my day" tool:** `kudu label --day YYYY-MM-DD`.
   - A keyboard-driven terminal UI that walks through the day's merged stretches (not raw events). For each
     one, the user picks a context and an activity type.
   - The model's guesses are pre-filled, so most answers are one key.
   - **Target: a real working day takes about 15 minutes or less.**
   - Labels are stored encrypted and used as the answer key.
4. **The eval:** `kudu eval --days ...`.
   - It reports context accuracy and activity-type accuracy against the labels, broken down by rules, cache
     and model. It also reports the share of time the rules covered.
   - On the persona weeks, the fixtures' true contexts are the key.
5. **Metrics:** fill I1's per-context mapping, so per-context totals work. Add per-activity-type totals
   and the first "preferred for" table (tool × context × activity type, from `KUDU_TOOL_LAYER.md`).

## The tests (this is the deliverable)
1. **Persona weeks.** Context accuracy and activity-type accuracy are recorded as the baseline. Set a
   target from it, and say why.
2. **Rules are deterministic,** and a confirmed rule always wins over the model.
3. **The cache:** a title seen twice calls the model once.
4. **The sidecar:**
   - it exits after every job;
   - memory returns to the daemon's level;
   - it never runs on battery below the threshold;
   - it has no network access (test it).
5. **A model download with a wrong SHA-256 is refused.**
6. **Privacy:** planted secrets in titles never appear in plain text outside the store, including model
   prompts or logs.
7. **The label tool:** a scripted run through a fixture day stores the labels, and the eval reads them back.
8. **A real-data dry run.**
   - Read Ahmad's real days (14 Oct onward) over IPC, run the suggester and the classifiers, and report what
     they would propose: the number of suggested contexts, the share of time covered by rules, and the
     model's share.
   - **Don't put his titles or file names in the report, only counts and shares.** Write nothing to his
     store.
9. **Budget:**
   - the daemon unchanged (0.5%, 30 MB, 2 wakeups a second);
   - a day's classification job's duration and peak memory on this Mac.
10. **Everything from I1 to I4 still passes**, with the mutation check at 100%. Add mutations for rule
    precedence, the cache, the battery rule and the SHA-256 check.

## Rules
- **Licences:** every new crate as before. The model's licence and llama.cpp's (MIT) go in the report.
- **No secrets in source.**
- **Subagents:** up to three for disjoint work (the label TUI, the sidecar, the eval). You own the
  classification design and the privacy behaviour.
- **Out of scope:** Apple's built-in model (I5b), the dashboard (I6), the launcher (I6b), MCP (I9). Note
  anything you're tempted to start instead.

## Output
1. Commits on `main`, not pushed.
2. **`docs/CONTEXTS.md`:** the rules, the suggester, activity types, the model and when it runs.
3. **`docs/sessions/session_I5_contexts_model.md`:**
   - proven, assumed, decisions;
   - the eval on the persona weeks;
   - the real-data dry run (counts only);
   - the model's licence and size;
   - budget.
   - **Ahmad's steps:**
     - push;
     - reinstall Kudu Dev (**Always Allow**);
     - `kudu contexts suggest`, then confirm;
     - label 3 working days with `kudu label`;
     - `kudu eval` to record the real baseline.
