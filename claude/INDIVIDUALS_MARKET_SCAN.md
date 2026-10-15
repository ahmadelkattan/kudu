# Kudu (codename solo; mpire for individuals): market scan summary (updated 14 Oct 2026)

- Full doc (Claude Doc): https://claude.ai/code/artifact/9ef41aff-6636-4c28-ba75-52e894d2da40
- Build plan: `claude/SOLO_BUILD_PLAN.md`
- Next session: `claude/SOLO_BUILD_R1_KUDU_RENAME_PROMPT.md`

## Decisions (Ahmad, 13–14 Oct 2026)
- Launches as its own individual sub-brand; merging with mpire can come later. No brand tension.
- **Name: Kudu**, at yourkudu.com (14 Oct).
  - The company name can be anything, for example mpireapp, with mpire and Kudu as its products.
  - The GitHub repo is `kudu`; the Mac folder keeps the codename `solo`.
  - The name check was kept light on purpose; see the Naming section of the plan.
- First public release must be a real downloadable agent that already does the v1 features. No marketing before it works (calendar archetype page goes live on launch day, not as a teaser).
- Mac first, but Windows must not be late (most customers are on Windows) → shared Rust core, Windows in closed beta before public launch, launch both together. A real Windows laptop is available for testing.
- Build starts on the current Mac (Monterey, 8 GB) with the llama.cpp local-model path (also the Windows path); a new MacBook Pro arrives 30 Oct for Apple's built-in model. The old Mac stays the worst-case budget test machine.
- Headline risks = (1) fear of security/data leaks, (2) fear an always-on agent slows the laptop. Product is positioned as "the safe one and the light one".
- **Third pillar (15 Oct): "the layer above all your tools."** People drown in apps and in a new AI tool or agent every week. Kudu makes any number of them manageable: your stack, what each tool is best for (for you), a "Start with Kudu" launcher, next-step chips and work threads across tools. This keeps Kudu out of the "yet another AI agent app" pile. Spec: `claude/KUDU_TOOL_LAYER.md`.
- Added segment: "multi-hat builders" — people juggling a job, side project, course and AI tools on one laptop, with general (not billing/review-specific) needs. Likely v1 launch target.

## Thesis
A private, cross-tool *analyst* of how one person works: observe behaviour on the laptop → insight → a small action or a document the person must produce anyway. Not a chat app, not a task agent (Claude/ChatGPT/Gemini/Copilot/Superhuman Go own that). Feed the AI apps via MCP instead of competing.

## Segments
- Multi-hat builders (likely v1 target): context-switching between job / side project / studies; scattered files and AI chats; early adopters who share. Willingness to pay unproven → test in beta.
- Freelancers/consultants: clearest willingness to pay (timesheets) → "client" mode.
- Employees with reviews/status updates: biggest group, spreads to managers → "job" mode (weekly updates; reviews need months of history).
- Also: developers, ADHD/time blindness (community wedge), burnout-prone, students (volume, low revenue).
- One engine for all: everything is organised by **context** (job, side project, course, client), auto-detected and user-confirmed; modes switch on per context. The beachhead choice only decides the first-run experience, the launch message/channels, and which modes get polished before launch.

## Landscape (Oct 2026)
- Platforms converge on daily brief + agents + connectors + memory; all connector-based, none models behaviour. ChatGPT Pulse replaced by scheduled/monitoring tasks (Jun 2026). Claude Cowork tasks cloud-by-default since 6 Oct 2026.
- OpenAI ChatGPT "Computer History" (Mac; Pro/Business/Enterprise): accessibility-based capture, processed on OpenAI servers, memories stored as unencrypted Markdown.
- Closest competitor: Littlebird ($11M seed Mar 2026; text-only screen capture, cloud, routines). Others: HeyClicky (Farza, YC), Dayflow (MIT, YC), Screenpipe (source-available, enterprise), Highlight (teams), Cronus, DoneThat, Gyroscope.
- Dead/pivoted: Rewind (Meta, shut Dec 2025), Rize ("Whoop for work" 2020 → agency billing), Clockwise (shut 27 Mar 2026), Motion → SMB, Recall reworked.

## v1 scope
Context timeline, work rhythm (incl. calendar meeting load), open loops, "where was I", weekly receipts, AI usage mirror, archetype + monthly card, local MCP server, and the tool layer (your stack, "preferred for", tool cards, launcher, next-step chips, work threads, sprawl stats). One permission (Accessibility), no screen recording.
Later: Oura/WHOOP, freelancer mode, Gmail unanswered heuristic, shared-file radar + tracked links, team space (opt-in aggregates) → mpire.

## Stack
Rust workspace with a shared core (event model, SQLCipher-encrypted SQLite, metrics, licence check, local MCP) + OS capture in Rust (`objc2` on Mac, `windows` crate on Windows) + a tiny always-on daemon (`solod`) + Tauri v2 dashboard on demand. On-device AI: llama.cpp with Qwen3.5 0.8B–2B on both OSes; Apple Foundation Models on supported Macs (after 30 Oct); Windows ML for GPU/NPU when present. Local IPC only, no open port. Notarised direct download (Mac App Store blocks Accessibility); signed installer on Windows.

## Lightweight budget (targets, to prove in testing)
Tracker <1% CPU avg, ~100 MB RAM, event-driven, no screen capture. Dashboard only uses memory while open. Categorisation via rules + cache, small model only for new titles. Summaries batched when plugged in/idle; models load only for the job. Design for CPU on Windows (<10% of Win11 PCs have Recall-capable NPUs). Guardrails: pause on low battery/calls; in-app resource meter.

## Safety commitments
Encrypted local DB (Keychain / Credential Manager); no screenshots/keystroke content/audio by default; only network calls = licence + updates, shown in a network log; exclusions + delete last hour/day + export/wipe; open-source capture agent + outside audit; cloud extras opt-in, E2E or aggregates only; never an employer view.

## Subscriptions with a local app
Signed licence token (Ed25519) issued at sign-in, verified offline with an embedded public key, refreshed whenever online; expiry = billing period + grace (e.g. 14 days monthly / 30 annual; Adobe checks every 30 days, allows 30–99 days offline). Past grace, paid features pause, while data stays readable and exportable. Device limits are enforced at refresh. Tools: Paddle or Lemon Squeezy (merchant of record, EU VAT), Keygen or a Supabase signing function.
**Tiers are on hold (Ahmad, 15 Oct): what's free and what's paid needs a revisit before any licensing work.** The earlier draft (Free: local tracking, rhythm, open loops, 14-day history, monthly card; Pro, $6–20 a month: full history, receipts, AI summaries, integrations, sync, the Claude/ChatGPT connector; a Freelancer tier for timesheets) is not a decision. Until it's revisited, sessions build every feature ungated.

## Roadmap
Build sessions I1–I9 to a closed alpha (see `claude/SOLO_BUILD_PLAN.md`): I1 foundations → I2 Mac capture → I3 Windows capture → I4 browser extension → I5 contexts + local model (max) → I5b Apple model (after 30 Oct) → I6 dashboard → I7 open loops + where was I → I8 receipts, AI mirror, card → I9 local MCP, network log, licence stub → alpha (~20 multi-hat builders) → Phase C beta readiness → public launch Mac + Windows.

## Open questions
Confirm the launch target in the beta (multi-hat builders first, freelancer/employee modes inside); whether multi-hat builders will pay; whether device-side Google API calls avoid CASA.
