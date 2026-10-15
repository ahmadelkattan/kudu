# Session I4: the browser extension, after a title-churn fix and a reinstall fix

15 October 2026, 17:05–22:10 CEST, on the old MacBook Air (Intel Core i5-5350U, 2 cores /
4 threads, 8 GB, macOS 12.7.6), unattended. You used the Mac at times (input 25 s before one
check), so I drove no UI. Every browser test ran in **headless** Chrome for Testing, which never
takes the focus. Your Kudu Dev (pid 29638, the build you installed at 16:57) kept recording
throughout. I only read it over its socket and never restarted it, and your Chrome and its
profile were never touched.

**Headline.**
- **Part 0, title churn: an hour of real spinner titles is 6 events, not hundreds.** Window and
  tab titles are now normalised in the core (spinner and progress glyphs, a leading unread
  counter, a bare percentage). A title that keeps changing within the same app and document
  folds into one event. A change of app, document or page still splits at once, and so does a
  page's first title.
  - The test replays 15 Oct's real Terminal title (`… — ◐ task — …`/`◑`), Slack counters, an
    unknown spinner and a percentage: 2,700+ title changes in, 6 events out.
  - Your own daemon, still the old build, stored about 4,070 window events during this
    session's first 3 h 46 m, almost all of them Terminal's spinner. **The same titles replayed
    through the new rules make 87 events** (Terminal: 4,031 → 55, every one a real change of
    Terminal's job or of app).
- **Part 0, the reinstall: fixed and tested.**
  - I reproduced your `launchctl bootstrap failed: 5: Input/output error` 3 times in 3. The old
    install booted the agent out and loaded it again at once, while launchd was still tearing
    the old job down. The install now waits for launchd to unload it and for the old daemon to
    release its store lock, then loads the new one. A test installs three times in a row against
    a running daemon.
  - **The key: "Allow" is not "Always Allow".** The Keychain item's partition list holds one
    `cdhash:` per approved build. Yours now holds the 16:57 build's hash; while your first two
    new daemons were failing, it didn't. So the foreground read succeeded without approving the
    daemon. The install now checks, with the installed binary and no dialog allowed, that the
    daemon can read the key, asks again if not, and touches nothing until it can.
  - **Accessibility did carry over.** Every daemon started at 16:57 logged "accessibility
    granted". The "NOT granted" was the status `install` printed before the watcher had
    reported. The socket now answers only after the watcher's first report.
  - The install ends with plain `RECORDING:` and `ACCESSIBILITY:` lines, and how to re-tick.
- **Part A: the extension works end to end in a real browser.**
  - Tab switches land in the browser bucket in **48–108 ms** (target: 2 s), with the right
    domain and title.
  - Incognito windows (with the extension allowed in incognito) and a bank page are never
    stored: not in the database, the WAL or the file's bytes.
  - URLs lose their query, fragment and `user:pass@`.
  - With the daemon off, 12 tab switches in 30 s made **3 attempts and no console errors**.
    Once the daemon was back, the next switch landed in 73 ms.
  - The join shows the page's domain and title on the browser's time, and without the
    extension the same time stays "page hidden".
- **Budget, 30 minutes with the extension (a tab switch every 10 s, a title change every 30 s):**
  the daemon used **0.055% of one core, 9.2 MB, 0.87 wakeups a second**, inside every target.
  The extension's own process used 0.05% of one core. **But the browser is measurably heavier,
  not "within noise":** Chrome used 23.9 s of CPU against 19.2 s in the same 30 minutes without
  the extension (1.32% against 1.07% of one core). The difference is about 20 ms of Chrome's CPU
  for each of the 238 messages, mostly the browser starting the native host, plus about 10 ms
  in the host itself. At this deliberately busy rate (8 messages a minute) that is 0.4% of one
  core in all; at a more usual tab switch or two a minute it is under 0.1%. It is decision 1's
  cost, and decision 1 is the brief's (no held connection). Your call: see "For you", step 7.
- **Tests:** 222 pass (I2b: 183), 18 ignored (8 new: 7 browser runs and the reinstall).
  **The mutation check catches 101/101** (26 new), 5 skipped (Windows-only). Clippy, fmt,
  `cargo deny` and the secret check are clean.

## Part 0: title churn

### The rules (`docs/EVENTS.md`, "Title churn")

**1. Normalisation** (`crates/core/src/privacy/title.rs`). It is applied to window and tab titles
before redaction. A title is read as words between separators (`—`, `–`, `-`, `|`, `·`, `•`,
`◂`, `▸`, `»`, `›`). It takes out:
- a word made only of spinner or progress glyphs, as the first or last word of a part:
  Braille dots, `◐◑◒◓` and the other circles, Claude Code's stars `✢✳✶✻✽`, hourglasses,
  progress bars. A `·` that opens the title (Claude Code's frame) goes too;
- an unread counter `(3)`, `(12+)` or `[3]`, as the first word of a part. **Never at the end**,
  because `report (1).xlsx` and `report (2).xlsx` are two files. (Your real titles had
  `topic_1_ex_template` and `topic_1_ex_template (1)` in Excel: they stay two.)
- a bare percentage as the first or last word of a part.

**2. Folding** (`crates/core/src/heartbeat.rs`, `TITLE_SETTLE_MS` = 5 s). This is for spinners the
list doesn't know. It only applies when the data differs **by the title alone** (same app,
document, URL, flags):

| case | result |
|---|---|
| the title last changed 5 s ago or more | split at once |
| the event began with a new page, document or app, and this is its first title | split at once (a page loads, then its title arrives) |
| the title changed under 5 s ago, after a title-only change | fold: the event keeps its title, the new one waits |
| the waiting title is seen again 5 s after it appeared | it settles: the event ends where it appeared, a new one starts there |

The settle is retroactive, so a settled title starts at the instant it first showed, not 5 s
late. The store only ever moves an event's ends, never its data, so no written title is
rewritten.

**Found by the browser tests, and fixed: a page's first title.** At first the fold took a
page's title, arriving 100 ms after its URL, for churn. The right title would have shown only
after it settled 5 s later. Hence the "first title" row above, with its own test and mutation.
The same work showed that the settle could, in a rare case, rewrite an event already written
(an hour's cut falling on a change), and the store wouldn't have kept it. It now never
rewrites a written event.

### What it does to real titles

- The 15 Oct Terminal title, both spinner frames:
  `repo — ◐ I2B_MAC_MERGE_FIXES — caffeinate ◂ claude --dangerously-skip-permissions — 146×37`
  → `repo — I2B_MAC_MERGE_FIXES — caffeinate ◂ claude --dangerously-skip-permissions — 146×37`.
  (The tests use `repo` for the folder: the brand scan forbids the codename.)
- `tests/churn.rs`, an hour through the recorder and the store: 600 s of `◐`/`◑`, 300 s idle
  (`✳`), 300 s of Slack with its counter rising every minute, 1,200 s of a Braille spinner on
  another task, 600 s of an unknown spinner (`◇`/`◆`), 600 s of a percentage. **2,700+ title
  changes in, 6 window events out**, and the real changes (a new task, an idle Claude, another
  app, another job) are exactly where they should be.
- **Your live store during this session (the old build), replayed:** I exported it over the
  socket (to the scratch folder, deleted after). I fed its window events from 17:05, one
  heartbeat a second, through the new normalisation and fold (a temporary example, not
  committed). Over 3 h 46 m: **4,063 window events in, 87 out; Terminal's 4,031 → 55.** The 55
  are real: Terminal's job changing (`caffeinate ◂ claude`, `git ◂ claude`, `security ◂ claude`)
  and other apps in between. Your database grew from 404 KB to 1.2 MB in those hours. With the
  new build, that is about 2% of the rows.
- The persona weeks still match their keys (no persona title has a glyph, a counter or a
  sub-5-second title change).

**Mutations (11):** glyphs kept; counters kept; percentages kept; a counter stripped at the end
too; glyphs stripped anywhere; the core not normalising; no fold; a document change folding; a
settled title starting late; a waiting title never settling; a page's first title folding.
One older test changed: `store.rs`'s WAL test wrote 4,000 title-only changes to grow the WAL,
which now fold, so it alternates two apps instead.

## Part 0: the reinstall

### What happened on your reinstall (16:57)

From `~/Library/Logs/Kudu Dev/daemon.log` and the Keychain item's access list (read with
`security dump-keychain -a`, which shows no secret):
1. **The I/O error:** the script booted out your running daemon (pid 74443: "signal 15: flushing
   and stopping") and loaded the new one straight away. launchd was still tearing down the old
   job, and refused with `5: Input/output error`. I reproduced it exactly with the old code: 3
   failures in 3 runs of the new test.
2. **"key: found", then "The user name or passphrase you entered is not correct":** two new
   daemons (29474, 29610) started without a store. The third (29638, the one recording now)
   read it. The item's ACL trusts the app by its designated requirement (the "solo dev"
   certificate), which survives rebuilds. But its **partition list** holds one `cdhash:` per
   approved build (`cdhash:c0b05636…` and `cdhash:c06d99d0…`, the 16:57 build). A daemon
   without UI is refused until its hash is there. The foreground read can succeed without
   adding it: **"Allow" lets that one process read the key once; only "Always Allow" adds the
   build.** The likeliest story is "Allow" (or a dismissed dialog), then "Always Allow" on a
   later run, after which the daemon's next 60-second retry opened the store.
3. **"Accessibility NOT granted":** it was granted. Every daemon from 16:57 logged
   `accessibility granted` at start, and your status says granted. The daemon answered its
   socket before the watcher had reported its first state, so a `status` in that window showed
   the watcher's default ("not granted") with its help text. `install` polls every 250 ms and
   could hit it. The grant is keyed on the designated requirement (identifier and the "solo dev"
   leaf), which a rebuild signed with that certificate keeps.

### What changed

- `launchd::install` stops the agent, waits until launchd has unloaded it **and** the old daemon
  has released `daemon.lock` (it holds it until it exits, after its flush), then loads the new
  one, retrying a refusal for up to 10 s. `uninstall` waits the same way.
- `kudu install` reads (or creates) the key in the foreground, then runs the installed binary's
  hidden `check-key`: the key read with `SecKeychainSetUserInteractionAllowed(false)`, as the
  daemon reads it. If that fails, it says "choose Always Allow, not Allow" and asks again, up to
  3 times. Then it stops **before** touching the running daemon.
- The daemon binds its socket early but answers only after the watcher has started.
- The install ends with:
  ```
  RECORDING: YES. The daemon opened the store and is recording.
  ACCESSIBILITY: granted (window titles and documents are recorded).
  ```
  or the NO versions, with what to do. That includes "if Kudu Dev is already ticked, untick it
  and tick it again: macOS can keep a tick for an older build".
- `scripts/install-macos.sh` no longer prints "Next: grant Accessibility" unconditionally.

**Tests:** `crates/cli/tests/install.rs` (ignored: it loads a LaunchAgent under a test label on a
scratch store) installs three times in a row against a running daemon. It checks that each
install says RECORDING: YES, that a new pid answers each time, that the old one is gone, and that
the old daemons stopped cleanly. Mutations: "the running daemon isn't waited for" (it brings
back the exact I/O error) and "the key isn't checked".

**Not tested:** the "Allow" path itself. It needs someone to click a Keychain dialog, which an
unattended session must never raise.

## Part A: the extension

How it works, what it reads, its permissions and where each browser keeps its host manifest are
in [docs/BROWSER_EXTENSION.md](../BROWSER_EXTENSION.md). In short:

- `extension/`: Manifest V3, plain JavaScript, `tabs` and `nativeMessaging` only. Event-driven,
  one message per change through the native host. Private tabs send only `private`; excluded
  domains (the daemon's rules, fetched and versioned) and other extensions' pages send only
  `excluded`. It backs off quietly. Its id `ipgmkjgdpdebnbibeegemffleikdpmcn` is fixed by the
  manifest's public key.
- The native host is the `kudu` binary, started with the extension's origin. It names the
  browser from the OS, relays to the daemon's socket, and never opens the store.
- The daemon keeps one tab per browser and extends it with its tick while that browser is in
  front, until another app comes to the front. Leaks are refused and counted
  (`kudu status`: "browser extension: … REFUSED").
- `kudu install` registers the host with each installed Chromium browser; `kudu uninstall`
  removes it.
- The tool registry (`crates/core/src/tools.json`: 63 tools in 16 categories, version 1) and
  `kudu tools`.

### What is proven

| # | test | result |
|---|---|---|
| 1 | three local pages with planted titles, opened, then six switches (`e2e_browser_1`) | each lands in the browser bucket with its domain and title: switches **48–108 ms**, new tabs 190–354 ms (target 2 s). The browser is named `com.google.chrome.for.testing` by the host, from the OS. The planted window title of the browser never lands |
| 2 | an incognito window with a planted title, the extension allowed in incognito (`e2e_browser_2`) | the extension reported it (as `private`), the daemon refused nothing, the time is excluded, and the title and host are in neither the database, the WAL nor the raw bytes |
| 3 | `secure.chase.com` (a default-excluded bank) served locally under that name (`e2e_browser_3`) | ≥ 3 s of excluded time, no domain, no title, nothing of `chase` in the bytes; the extension dropped it itself (refused 0) |
| 4 | `http://someone:hunter2@alpha.planted.test/norm?token=…#…` (`e2e_browser_4`) | stored as `http://alpha.planted.test/norm`; none of `someone`, `hunter2`, the token or the fragment in the bytes |
| 5 | the daemon stopped, 12 tab switches over 30 s, then back (`e2e_browser_5`) | **3 attempts**, back-off 5 s → 10 s → 20 s; no runtime or manifest errors (chrome://extensions' own list); once back, the next switch after the back-off landed in **73 ms** |
| 6 | the join (`e2e_browser_6`) | without the extension, 8.2 s of the browser's time with no domain, document or title ("page hidden"); with it, 5.8 s showing `beta.planted.test` and its title |
| 7 | title churn | `tests/churn.rs` (above) |
| 8 | budget | below |
| 9 | everything from I1 to I2b | 222 pass; the mutation check catches 101/101 (below) |

Also:
- `crates/daemon/tests/browser.rs`, the daemon over its real socket: a tab extended only while
  its browser is in front, then not after it left until the next report; private, excluded and
  leaked reports stored as excluded time, nothing in the bytes, leaks counted (3); out-of-order
  reports dropped; `none` stops the tab; URLs normalised.
- `crates/cli/tests/native_host.rs`, the real binary as host: no daemon gives `daemon_off` and
  creates no file; a foreign origin is refused; two messages in one run; **about 10 ms of CPU
  per message**, almost all process start.
- The extension's own rules (`node --test extension/test/*.test.mjs`, 4 tests): the same domain
  cases as the core's; incognito → `private`; excluded → `excluded`; other pages → URL, title,
  flag.
- The id from the manifest's key equals the brand's; the manifest has exactly the two
  permissions, no host permissions, no content scripts; `extension/brand.js` equals the brand.
- Host registration on temp homes: only installed browsers (an empty `NativeMessagingHosts`
  folder doesn't count: your Mac has them for Edge, Brave and Arc, made by another app, with none
  of the three installed). Uninstall removes every copy and nothing else, and registering twice
  is the same.
- The join and the core's new rules: unit tests, the persona replay unchanged.
- `kudu tools`: the multi-hat persona's Monday adds up to its active time.

### What is assumed, and not yet proven

- **Your Chrome is 106 (October 2022).** Chrome for Testing starts at 113, so the tests ran on
  Chrome for Testing 150, the last build for macOS 12 (155 needs macOS 13). The extension needs
  102 or newer (`minimum_chrome_version`). Everything it uses (module service workers, IndexedDB,
  promise-based `sendNativeMessage` and `windows.getLastFocused`) is older than 106, but nothing
  ran on 106 itself. Step 4 of your checklist is that check. Consider updating Chrome: 106 has
  had no security fixes for three years.
- **Headed browsers:** the tests are headless, so the OS never brought the browser to the front.
  The test played the watcher, saying Chrome for Testing was in front. In a headed browser,
  `windows.onFocusChanged` fires as the app gains and loses focus, and the extension reports
  then. That is standard Chrome behaviour, but not seen live here.
- **Edge, Brave and Arc:** the same extension and the same host. None is installed on this Mac,
  so registration is unit-tested, not seen live. Arc's folder (`Arc/User Data`) is confirmed by
  the empty folder another app made, not by Arc.
- **Windows:** none of the new Windows-only code was compiled here: the registry helpers, the
  parent-process walk past `cmd.exe`, and `run_windows.rs`'s new option. They mirror existing
  patterns in the same files, and their pure parts are unit-tested here. CI will build them on
  your push (if billing allows), and I4w runs them.
- **An extension disabled while its browser stays in front** keeps its last tab extended until
  another app comes to the front (then it stops). Nothing tells the daemon sooner.

### Decisions I made

1. **Messages go one at a time (`sendNativeMessage`), not through a held port.** A connected port
   (`connectNative`) keeps the service worker alive, which the brief rules out. Each message
   starts the host (about 10 ms of CPU), so a switch every 10 s costs 1 ms a second, outside
   the browser.
2. **State in IndexedDB, not `chrome.storage`.** `chrome.storage` needs a `storage`
   permission, and the brief allows two. IndexedDB needs none. It holds rules, back-off state and
   counters, never an address or title; the last tab sent stays in memory.
3. **The browser is named by the OS, not the extension** (the host's parent process). On macOS
   that is LaunchServices, or else the bundle of the parent's executable, because headless
   Chrome isn't a LaunchServices app. On Windows it is the first ancestor past `cmd.exe`.
4. **A report always carries `private`, read separately from the private drop,** so a broken
   extension's leak is refused and counted rather than silently stored. Same for pages on
   excluded domains: the daemon checks again and counts. `kudu status` shows REFUSED.
5. **Other extensions' pages are excluded** (`chrome-extension:` …: a password manager's vault),
   in the extension and in the core, for tabs and windows. **`data:`/`blob:`/`javascript:` URLs
   keep only their scheme**: the URL is the content.
6. **A browser's tab is stale once another app comes to the front,** until the extension reports
   again (on the focus change it always sends). So a removed extension can't leave a page
   showing forever.
7. **Reports are ordered by a session id and a number.** Each message comes in its own host
   process, so two can arrive swapped.
8. **The domain isn't sent.** The brief lists URL, title, domain and private flag as the most
   it may send. The core derives the domain from the URL, so the two can't disagree. The
   extension computes it only for its own exclusion check.
9. **`none` when no window it may see is in front.** An incognito window the extension isn't
   allowed in is invisible to it, so on focus loss it says "no tab", and the browser's time
   stays hidden rather than going to the last normal tab.
10. **A page's first title splits at once** (the fold, above), found by the browser tests.
11. **Chrome for Testing 150** in `target/cft/` (scratch, per user), downloaded by
    `scripts/e2e-browser-macos.sh`: the last build for macOS 12. Headless, so the tests run
    while someone uses the Mac.
12. **The test plays the watcher** (the in-process daemon, `Headless`, with the app in front set
    by the test). For the budget, a real `kudu daemon` process with the hidden
    `--test-frontmost` flag, because a headless browser is never in front.
13. **Host manifests only for a real install** (the default label and store). A test install
    never writes into the browsers' folders; tests put the manifest in the temporary profile's
    own `NativeMessagingHosts`.
14. **"Installed" means the app in `/Applications` or `~/Applications`, or a `Local State` in
    the profile folder.** Not just a `NativeMessagingHosts` folder, which other apps create.
15. **The private key** is in `~/solo/.private/` (0700, ignored, refused by the secret check). It
    is only needed to pack a `.crx`; nothing here does.
16. **`extension/brand.js` is generated and committed** (`kudu brand --extension-js`), with a
    test, because the extension loads from the repository as it is.
17. **Chrome for Testing is a browser** (fails closed like the others), so the tests' browser
    behaves like yours.
18. **Subagents (2, Sonnet):** the tool registry, and the host registration (macOS folders,
    Windows registry). I read both diffs: I simplified the Windows registry helper and renamed
    test strings the brand scan refused. I own the privacy behaviour and the join.

## The mutation check

`python3 scripts/mutation-check.py`: **101/101 caught**, 5 skipped (the Windows pipe, lock and
supervisor). That is I2b's 75 plus 26 new:

- **Part 0 (13):** the title rules (6), the fold (4), the reinstall (2), and `launchd::stop`
  waiting for the store lock (below).
- **Part A (13):** the extension's private-window drop, its exclusion rules, and its back-off.
  These three run in Chrome for Testing: the mutation edits the JavaScript and the e2e test
  must fail. Then the join; the daemon's "stale after leaving the front" and its leak count;
  the core's other-extension pages, `data:` URLs, and the excluded flag; a page's first title;
  registration of an uninstalled browser; the extension id against the manifest's key; the
  registry's domain-before-app.
- **Found by the full run, and fixed:** "the running daemon isn't waited for" was missed once.
  The I/O error is a race, and that time the old daemon exited quickly enough. The reinstall
  test now pauses the old daemon (`SIGSTOP`) for 1.5 s as the second install begins, so launchd
  is certainly still tearing it down. The mutation is now caught 3 times in 3, and the fixed
  code passes 3 times in 3. A unit test of `launchd::stop` waiting for the store lock, with its
  own mutation, was added at the same time.

## Budget

`scripts/e2e-browser-macos.sh --budget 30`, 20:54–22:00, release build. Nobody used the Mac
(no input for 16 minutes when it began). Each half is 30 minutes against a fresh scratch store:
- a real `kudu daemon` process (its macOS watcher running, with the hidden `--test-frontmost`
  saying Chrome for Testing is in front, so the 1 s extension of the tab runs), measured from
  outside by `kudu-budget --pid`;
- headless Chrome for Testing 150 with four local pages: **a tab switch every 10 s (178) and a
  title change on the tab in front every 30 s (59)**;
- every Chrome process sampled with `ps` every 10 s, by role.

| | with the extension | without (the control) | target |
|---|---|---|---|
| **daemon CPU, average** | **0.055% of one core** (p95 0.070%) | 0.043% (p95 0.054%) | < 0.5% |
| **daemon memory** | **RSS max 9.2 MB**, footprint 2.5 MB | 9.2 MB, 2.5 MB | < 30 MB |
| **daemon wakeups** | **0.87 a second** (p95 1.00) | 0.85 (p95 1.00) | < 2/s |
| daemon writes | 938 SQLite pages (31/min), 18 KB/min to disk | 658 pages, 9 KB/min | |
| reports from the extension | 238, refused 0 | none | |
| **Chrome, all processes** | **23.9 s of CPU: 1.32% of one core** | 19.2 s: 1.07% | not heavier |
| browser process | 13.2 s | 9.7 s | |
| GPU process | 7.2 s | 6.6 s | |
| renderers (the pages) | 1.7 s | 2.2 s | |
| utility processes | 0.8 s | 0.8 s | |
| **extension processes** | **0.91 s: 0.05% of one core**; RSS 52 MB average, 63 MB max | 0.0 s; RSS 55 MB | |

- **The daemon passes, with room.** Against I2b's 0.040% / 9.1 MB / 0.90, the extension adds
  0.01–0.015 points of one core, for writing the tab's events. The control's 0.043% is the
  baseline on this run.
- **The extension's service worker** runs in an extension process. It used 0.91 s of CPU in
  30 minutes: about 4 ms per message, waking from sleep included. Its memory can't be told apart
  by `ps`: Chrome for Testing runs its own component extensions in the same kind of process (the
  control has one too, at 55 MB), and the extension processes measured 52–63 MB either way. The
  worker itself adds nothing that stands out from that.
- **The browser is heavier with the extension, by 4.6 s in 30 minutes (+0.26 points of one
  core, +24%).** One run each way, so the noise isn't known. But the difference sits where the
  extension's work is: the browser process (+3.5 s), which starts a native host for every
  message (238), and the extension process (+0.9 s). The host processes themselves (about 10 ms
  each, 2.4 s in all) aren't in the Chrome numbers.
  - **Why:** every message starts `kudu` afresh (decision 1). A held port (`connectNative`)
    would start it once, but it keeps the service worker awake, which the brief rules out.
  - **What it means:** at 8 messages a minute, 0.4% of one core in all, Chrome and host
    together. Real browsing sends a message per tab switch or title change, usually one or two a
    minute: under 0.1%.
  - **What would cut it**, for you to decide (not started): a tiny dedicated host binary, a
    fraction of the 9 MB `kudu`; or a short-lived port kept for a few seconds after a change,
    then closed; or a held port after all.

The results are in `target/budget-browser-20261015-2054/` (not committed).

## Dependencies and licences

| crate | where | licence | why |
|---|---|---|---|
| `tungstenite` 0.30 (no TLS) | `kudu-e2e` only | MIT or Apache-2.0 | the browser tests' DevTools client |
| `sha2` 0.11 | `kudu-daemon` dev-dependency | MIT or Apache-2.0 | the test that derives the extension id from the manifest's key |

No new production dependency (one more `windows` feature, `Win32_System_Diagnostics_ToolHelp`).
`cargo deny check`: advisories, bans, licences, sources ok.

## For you

1. **Push** `main` (three commits: Part 0, Part A, this report). **CI hasn't run since R1.**
   Your last push ended with `Docs: I4 prompt [skip ci]`, and GitHub skips a whole push when
   its last commit says so, so I2b's code never ran in CI either. None of these three commits
   says `[skip ci]`, so this push runs it (if Actions billing is fixed). It will be the first
   Windows build of the I4 code.
2. **Reinstall Kudu Dev.** In Terminal, from `~/solo`:
   ```sh
   scripts/install-macos.sh
   ```
   - At the Keychain prompt, enter your password and choose **Always Allow**. If you choose
     "Allow", the install now says so and asks again.
   - It stops the running daemon and waits for it, so the I/O error shouldn't come back.
   - It registers the browser host: expect `browser extension host: Google Chrome (…)`.
   - It ends with `RECORDING: YES` and `ACCESSIBILITY: granted`. If Accessibility says NOT
     granted, untick and tick **Kudu Dev** in System Preferences → Security & Privacy → Privacy
     → Accessibility.
3. **Load the extension in your own Chrome:** `chrome://extensions` → turn on **Developer mode**
   → **Load unpacked** → `~/solo/extension`.
4. **Check that tab events arrive:**
   ```sh
   kudu probe --all
   ```
   Switch tabs in Chrome. You should see `browser` lines with each tab's title. Then
   `kudu status` shows `browser extension: com.google.chrome (… reports …)`, and
   `kudu timeline --day today` shows your pages instead of "page hidden".
   - Nothing shows? Reload the extension on `chrome://extensions` and switch tabs again; look at
     its "Errors" button. Chrome 106 is older than anything tested here (see "assumed").
5. **Keep using Chrome for work until Safari arrives** (I4b). Safari stays "page hidden" until
   then.
6. `kudu tools` shows your day per tool. The tool registry is `crates/core/src/tools.json`:
   correct anything wrong for you there.
7. **Decide on the browser's cost (Budget, above).** With a message per change, Chrome does
   about 20 ms of work for each one, mostly starting the native host. That is under 0.1% of one
   core at ordinary browsing rates, and 0.4% at a tab switch every 10 s. A smaller host binary
   is the cheap fix; a held connection is the bigger one, but it means reopening the "no held
   connection" decision.

## What I4w (Windows) should start with

1. Build on the laptop. This session couldn't compile the Windows code: the registry helpers
   (`win.rs`: `set_key_default`, `delete_key`), the parent-process walk (`native_host.rs`,
   `windows_ancestors`), and `run_windows.rs`'s `test_frontmost`.
2. `kudu install` there registers `HKCU\Software\Google\Chrome\NativeMessagingHosts\<host>`
   (and Edge's, Brave's) pointing at `%LOCALAPPDATA%\Programs\Kudu Dev\<host>.json`. Check with
   `reg query`.
3. Port `scripts/e2e-browser-macos.sh` to PowerShell: Chrome for Testing's `win64` build, the
   same six tests (`crates/e2e/tests/browser.rs` is macOS-only for its `ps` and bundle paths).
   The test daemon needs the pipe instead of the socket, and the host's `KUDU_DB` goes through
   `cmd.exe`.
4. Live-check that the host names `msedge.exe` / `chrome.exe` (first ancestor past `cmd.exe`).
5. Arc on Windows: find where it reads native-messaging hosts (not known; nothing registered
   for it now).
6. Don't touch the owner's Edge profile: Edge is his browser.

## What I4b (Safari, new Mac) should start with

1. A Safari Web Extension in an app wrapper (Xcode, the Apple Developer ID). The JavaScript is
   I4's: `privacy.js` as it is; `background.js` with `browser.runtime.sendNativeMessage`, which
   in Safari goes to the containing app's extension handler, not to a host manifest.
2. The relay is in the wrapper's native extension handler (Swift). It should talk to the same
   daemon socket with the same `BrowserTab` and `BrowserRules` requests, and name the browser
   `com.apple.safari` itself (Safari has no parent process to ask).
3. Safari's private windows: `tab.incognito` is available, and the same `private` rule applies.
4. The same six tests in Safari. `safaridriver` can automate it, but needs "Allow Remote
   Automation", a one-time setting for you.

## Out of scope, noted, not started

- Firefox (`moz-extension`, a host manifest in `~/Library/Application Support/Mozilla/NativeMessagingHosts`).
- Contexts and AI (I5), any UI, MCP, licensing, store publishing (the release extension id).
- **A lighter host.** One message costs about 10 ms of CPU, almost all of it starting the
  9 MB `kudu` binary. If tab switching is ever heavy, a tiny host binary would cut that.
- **A clock in a title** (`12:04:31`) still splits each second; no rule for it yet.
- **Gmail's `Inbox (3)`** keeps its counter (it ends a part). It changes minutes apart, not every
  second.
- **Chrome's other profiles' extensions:** each profile needs the extension loaded; the host
  manifest is per browser, so one registration covers every profile.

## Notes for later sessions

- **Headless Chrome for Testing on this Mac:** pages load fine. Two early hangs here came from my
  own leftovers (a stale local server, a profile still locked by an earlier run), not Chrome.
  The test harness serves its own pages and removes the profile's stale `DevToolsActivePort`.
- **`kudu export --out -`** writes a file named `-` (it doesn't mean stdout). I made one
  by mistake in the repository's folder, with your real export in it, and deleted it at once; it
  was never committed. Worth making `-` mean stdout, or refusing it.
- The brand scan reads only files git tracks: a new file is scanned only once it is added. Run
  `cargo test -p kudu-brand` after `git add`. Part 0's first commit failed it this way, on test
  strings with `KUDU_` in them, and was fixed before Part A.
