# Kudu — build session I4: the browser extension (Chrome, Edge, Brave, Arc), after a title-churn fix

## Context
Kudu is a local agent that understands how a person works across every app on their laptop. It has three
selling points:
- **Safe:** nothing leaves the laptop by default.
- **Light:** the always-on part costs close to nothing.
- **Above all your tools:** see `claude/KUDU_TOOL_LAYER.md`.

**Done, all on `main`:**
- I1, the core;
- I2, Mac capture;
- R1, the brand;
- I3 and I3b, Windows capture;
- I2b, the merge and the real-day fixes.

Kudu Dev records Ahmad's days on this Mac and his father's days on the Windows laptop. The reports are in
`docs/sessions/`.

**Today, browsers fail closed.** Their time shows as "<browser> — page hidden", because window titles of
browsers are never read. I4 makes the browser report its own active tab, privately, through an extension.
That's needed for the tool layer: many tools live in the browser (ChatGPT, Claude, Gemini, Google Docs,
GitHub).

**Safari isn't in this session.** It needs Xcode and an Apple Developer ID, and it comes as I4b on the new
Mac after 30 Oct. Ahmad uses Chrome for work until then.

## Running unattended
- **Don't stop to ask.** Log decisions under "Decisions I made".
- **Nothing may wait on a dialog.**
- **Never lock, sleep or log out.**
- **Don't reinstall or stop Ahmad's Kudu Dev,** and never touch his Chrome profile.
  - Tests use a separate test daemon, and browsers with temp profiles.
  - Branded Chrome no longer accepts `--load-extension`, so automated tests use **Chrome for Testing** or
    Chromium, downloaded per-user into a scratch folder.
- Don't push. Ahmad pushes.
- Stop only if `claude/` is missing.

## Read first
- `claude/SOLO_BUILD_PLAN.md` and `claude/KUDU_TOOL_LAYER.md`
- `docs/sessions/session_I2b_mac_merge_fixes.md`, especially "Notes for later"
- `docs/sessions/session_I2_mac_capture.md`, especially "What I4 should start with"
- `docs/EVENTS.md` (the browser bucket), `docs/METRICS.md` (§1.3, the browser join) and `docs/BRAND.md`

## Part 0: title churn (first, on its own commit)
**The problem:**
- While Claude Code works in Terminal, the tab title shows a spinner that changes every second.
- Kudu stored about 850 events an hour from it; `kudu.db` went from 92 KB to 232 KB in a day.
- Slack's "(3) Slack" unread counts, progress percentages and similar churn the same way.

**What to build:** title normalisation in the core, before the heartbeat rules, so every OS benefits.
- Strip leading and trailing spinner and progress glyphs (braille spinners, ✳ ◐ ● and the like).
- Strip unread counters such as `(3) `.
- Strip bare percentages.
- Fold title-only changes that keep flapping in the same app and document.
- Choose the rules, document them in `EVENTS.md`, and keep them conservative: a real change of document or
  page must still split.

**Done when:**
- A replayed hour of a spinner title produces a handful of events, not hundreds.
- The persona weeks still match their keys.
- Mutations cover the rules.

**Also in Part 0: the reinstall bug.** `scripts/install-macos.sh` fails when Kudu Dev is already running
(`launchctl bootstrap failed: 5: Input/output error`). It should stop the running agent cleanly first: boot
it out, wait for its lock, then bootstrap. Add a test that installs twice in a row.

On the same reinstall (16 Oct), the script said "key: found", but the new daemon then couldn't read the key
("The user name or passphrase you entered is not correct"), and Accessibility showed NOT granted although
the build was signed with the stable "solo dev" identity.
- The install must read the key in the foreground **with the installed app's own binary**, so the
  Keychain approval covers the daemon.
- It must end by saying plainly whether recording works, and what to do if Accessibility needs
  re-ticking.
- Find out why the Accessibility grant didn't carry over, and write it down.

## Part A: the extension
**Decisions already made (don't reopen them):**
1. **Manifest V3, one codebase** for Chrome, Edge, Brave and Arc, in `extension/`. TypeScript or plain JS,
   your choice. Firefox is noted for later.
2. **It's event-driven, with no polling.**
   - It listens to `tabs.onActivated`, `tabs.onUpdated` (only the active tab's URL and title) and
     `windows.onFocusChanged`, and sends a message only on a change.
   - **The daemon extends the last known tab with its own 1 s tick** while that browser is frontmost. The
     service worker stays asleep in between.
3. **It reaches the daemon through native messaging.**
   - The host name comes from `crates/brand` (`com.yourkudu.kudu.dev`). The host is the `kudu` binary in a
     host mode.
   - The host relays to the daemon over its socket or pipe with a new request variant. It **never** opens
     the store.
   - When the daemon is off, the extension backs off quietly: no retry storm, no errors shown.
4. **Privacy inside the extension, before anything leaves the browser:**
   - Incognito and private windows are dropped. The extension isn't allowed in incognito by default; if a
     user allows it, it still drops them.
   - The extension fetches the exclusion rules (banking and health domains, the user's own) from the daemon
     and drops excluded pages itself.
   - The core then applies the same rules and the URL normalisation again (query, fragment and user-info
     dropped), so nothing depends on the extension alone.
   - It sends the URL, title, domain and private flag only. **Never page content.**
   - For AI tools, that means chat titles only, never messages.
5. **Permissions:** `tabs` and `nativeMessaging`, nothing else. No host permissions and no content
   scripts. Write the one-sentence reason for each, for the store listing later.
6. **The extension's ID is fixed** by the public `key` in the manifest, so the native host's
   `allowed_origins` stays stable.
   - **The private `.pem` is never committed.** It isn't needed for unpacked loading.
   - Add it to `.gitignore` and the secrets check.
7. **Registration:**
   - `kudu install` writes the native-messaging host manifest for each installed Chromium browser:
     - macOS: the per-browser `NativeMessagingHosts` folders under `~/Library/Application Support/`, for
       Chrome, Edge, Brave and Arc (find Arc's);
     - Windows: the per-browser keys under `HKCU\Software\...\NativeMessagingHosts`.
   - `kudu uninstall` removes them.
   - Windows is built and unit-tested here. Its live tests come in **I4w** on the Windows laptop.
8. **Joining with window time:** once a browser reports through the extension, its "page hidden" time is
   replaced by the reported domain and title for the same span (`METRICS.md` §1.3). Without the extension,
   it stays hidden.
9. **The tool registry** (`KUDU_TOOL_LAYER.md`): a local, versioned data file of known AI tools and common
   work tools.
   - Each entry has its domains, app ids (macOS bundle ids and Windows exe names) and a category: AI chat,
     AI coding, docs, mail, chat, design, and so on.
   - Shipped with the binary, updatable later. **No network fetch now.**
   - Expose a `kudu tools` command listing today's time per registered tool.

## The tests (this is the deliverable)
1. **Tab events land.** Chrome for Testing (temp profile, extension loaded, test daemon) opens three local
   pages with planted titles and switches between them. Each lands in the browser bucket within 2 s with
   the right domain and title.
2. **Private windows never land:**
   - an incognito window with a planted title, with the extension allowed in incognito, is never stored;
   - nothing appears in the database, the WAL or the raw file bytes.
3. **Excluded domains never land.** A page on a default-excluded banking domain (served locally under that
   host name) has its time counted as excluded, with no detail, and its title isn't in the file.
4. **URL normalisation.** A URL with a query token, a fragment and `user:pass@` is stored without them.
5. **Daemon off.** Stop the test daemon: the extension stays quiet (no growing retries, no console errors),
   then reconnects when the daemon is back.
6. **The join.** With the extension, the browser's window time shows the domain and title. Without it, the
   time stays "page hidden".
7. **Title churn (Part 0):** replayed spinner and unread-counter titles fold into a handful of events.
8. **Budget.** A 30-minute run with a tab switch every 10 s and a title change every 30 s:
   - the daemon stays inside its targets (0.5% of one core, 30 MB, 2 wakeups a second);
   - measure the extension's service-worker CPU and memory in the browser's task manager or through
     DevTools, and report them;
   - the browser must not be made heavier than without the extension, within noise.
9. **Everything from I1 to I2b still passes**, with the mutation check at 100%. Add mutations for the
   extension's private-window drop, the exclusion fetch and the join.

## Rules
- **No secrets in source**, the extension's private key included.
- **Subagents:** up to three for disjoint work (the extension code, the host registration, the registry).
  You own the privacy behaviour and the join.
- **Out of scope:** Safari (I4b), Firefox, contexts and AI (I5), any UI, MCP, licensing, store
  publishing. Note anything you're tempted to start instead.

## Output
1. Commits on `main`, not pushed. The README gets an extension section.
2. **`docs/BROWSER_EXTENSION.md`:**
   - what it reads and why;
   - its permissions and their reasons;
   - where each browser keeps its host manifest;
   - how to load it unpacked.
3. **`docs/sessions/session_I4_browser_extension.md`:**
   - what is proven, what is assumed, decisions, budget;
   - **Ahmad's steps:**
     - push;
     - reinstall Kudu Dev (`scripts/install-macos.sh`, then **Always Allow**), which registers the native
       host;
     - in his own Chrome, open `chrome://extensions`, turn on Developer mode, then **Load unpacked**
       → `~/solo/extension`;
     - check with `kudu probe --all` that tab events arrive;
     - keep using Chrome for work until Safari arrives.
   - **What I4w (Windows) and I4b (Safari, new Mac) should start with.**
