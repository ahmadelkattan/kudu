# Session R1: the rename to Kudu, and the brand module

14 October 2026, on the old MacBook Air (Intel Core i5-5350U, 2 cores / 4 threads, 8 GB,
macOS 12.7.6), unattended, with no UI driving. Everything a person sees or a machine keeps
is now named Kudu, from one crate, and two tests keep it that way. `kudu install` moves an
existing Solo Dev install over without losing its data. Part 0 found and fixed a Windows build
failure in I2's code, which CI caught when you pushed I2 during this session.

**Headline.** Every name the product leaves on a machine or shows a person now comes
from `crates/brand`:
- the app and its bundle id;
- the login item's label and the Keychain service;
- the data and log folders and the files in them;
- the binary and the env-var prefix;
- the test notifications.

Each name has a dev value and a release value; dev is active.

**What enforces it:**
- Two tests scan the repository. Rust string literals, scripts and the workflow may not spell a
  name. Nothing anywhere may use the old one.
- Before the sweep, they listed 85 and 165 places; now they list none.

**`kudu install` moves a Solo Dev install over:**
- It stops the old agent, then moves the data and renames the database.
- It copies the key in the foreground. It opens the moved store with the new key and checks its
  integrity and event count, and **only then** deletes the old Keychain item. Last, it removes
  the old app.
- A failure is injected at every one of the migration's 14 operations in turn. Each failure up
  to the old item's deletion leaves the old install exactly as it was.

**Tests:** 155 pass (I2: 132), 10 ignored, and the mutation check catches all 53 deliberate
breakages (10 of them new). **Budget:** unchanged.
- The renamed daemon, 30 minutes under launchd: 0.036% of one core, at most 9.1 MB, 0.94 wakeups
  a second (I2: 0.038%, 9.2 MB, 0.91).
- The core alone: 0.048% and 4.9 MB (I1: 0.052%, 4.9 MB).

There was nothing to migrate on this Mac (no Solo Dev install), so on your first run
`kudu install` installs Kudu Dev fresh.

## Part 0: CI

When the session started, the latest run was I1's (`38393146227`, all green), and I2 wasn't
pushed. You pushed I2 at 16:15 (run `38578848570`), and **it failed on Windows**, at the
Build step. Every other job passed: both Macs, Linux, lint, licences and secrets.

- **The errors.** `cmd_delete` and `cmd_prune` in the CLI lost the type of their `.into()`
  calls (E0283). The only arm that said it was the daemon's, which is Unix-only, and Windows
  compiles without it.
- **The warnings.** Unix-only helpers were dead on Windows: `Request` and `Response`, the
  stub `daemon_client`, and the private-directory check in `Paths::ensure_dir`.
- **The fix.** Fixed in **`9accd20`**, a commit of its own built on I2's tree:
  - the two results are typed;
  - `print_daemon_status`, `fmt_ago` and the directory check are behind `cfg(unix)`;
  - the stub `daemon_client` is gone.

  Checked here with clippy (`-D warnings`) and the CLI tests on that exact tree. The Windows
  build itself is **unverified until you push**: I can't build for Windows here, because
  OpenSSL's build needs MSVC.

The Windows Perl fix from I2 (`8a35e5c`) is **still unverified**. The Windows job stopped
at Build, before the release build of the budget harness that the fix is about. Its debug
build did compile OpenSSL, but under PowerShell, as I1's run already had.

## What was built

| piece | where | what it does |
|---|---|---|
| **the brand crate** | `crates/brand` (`kudu-brand`, no dependencies) | `Names` with `DEV` and `RELEASE`, and `ACTIVE = DEV`. Display name, app bundle, bundle id (also the Keychain service, LaunchAgent label and native-messaging host), data and log folders per OS, MCP name, signing identity. The Windows pipe and Credential Manager target are derived from the bundle id. Also the binary, the files (`kudu.db`, `kudu.sock`, `daemon.lock`, `daemon.log`), the export format, the env-var prefix with `env_var()`, the test notification names, and the `LEGACY_*` values the migration needs. `all()` lists them all for the tests |
| **the brand tests** | `crates/brand/tests/names.rs` | test 1: no name outside the crate; test 2: no old name anywhere (see below). A dependency-free Rust lexer for string literals, with its own tests |
| **the migration** | `crates/daemon/src/migrate.rs` | the six steps, refusals that touch nothing, an undo journal, the point of no return, `detect()` for `kudu status` |
| **the CLI** | `crates/cli/src/main.rs` | the binary is `kudu`. `kudu install` migrates first (default store and label only). `kudu status` names the old install. `kudu brand` prints every name (`--shell` for `eval`, `--json`). Every message takes its names from the brand |
| **the crates** | `crates/*` | `kudu-*`, with the same split; `kudu-budget` for the harness. Paths, the plist, the Keychain service, the export tag, the daemon's log lines and help text all come from the brand. Thread names (`recorder`, `socket`, `client`, `signals`) and watcher names (`mac-app` …) carry no product name |
| **scripts** | `scripts/brand.sh` (new) and every script | build, then `brand_load target/<profile>/kudu`; `brand_env SIGN auto` reads `KUDU_SIGN` without typing the prefix; the Info.plist template is filled from `$BRAND_*` |
| **docs** | `README.md`, `docs/BRAND.md` (new), `EVENTS.md`, `MACOS_SIGNALS.md` | every name, where it lands, what changing it costs |
| **Part 0** | `9accd20` | the Windows build of I2's CLI |

## What is proven

"Caught" means `scripts/mutation-check.py` broke that part on purpose and the named tests
failed. **Final run: 53/53 caught**, 10 of them new for R1:
- four for the names (a name typed into a crate, a bundle id hidden in the plist's raw string,
  the old name in a message, the lexer missing raw strings);
- one for the plist's label;
- one for `kudu status`;
- four for the migration.

I1's and I2's 43 are all still caught. I also re-applied one brand mutation by hand to be sure
it fails for the right reason: the scan named `crates/daemon/src/paths.rs:9` and `kudu.db`.

| # | the brief's test | test | result | how we know it can fail |
|---|---|---|---|---|
| 1 | **No name outside the brand module** | `kudu-brand` `names::no_name_outside_the_brand_crate` | **pass**. It scans every string literal in the 75 Rust files outside `crates/brand`, and every non-comment line of the 11 scripts, hooks and workflow files. Before the sweep it listed 85 places | caught: a name typed into `paths.rs`; a bundle id hidden in the plist template's raw string; the lexer missing raw strings (its own test) |
| 2 | **No old name** where a person or a machine sees it | `names::no_old_name_where_a_person_or_a_machine_sees_it` | **pass** over the 111 files git holds (code, comments, docs, scripts, the lockfile, file names), with only the `LEGACY_*` definitions, `docs/sessions/` and `claude/` excepted. Before the sweep it listed 165 lines | caught: the old display name left in a CLI message |
| 3a | **The old store moves, the key moves, the store opens and passes its integrity check** | `migrate::tests::the_store_and_the_key_move_and_the_store_opens_with_the_new_key` | **pass**. The old store's last batch was still in its WAL, as after `kill -9`. After the move, the key read back from the new item opens `kudu.db`: `quick_check` and `cipher_integrity_check` pass, and all 12 events are there. The buckets' watcher names lost the old prefix, the stale socket is gone, and the agent, plist, old item and app are gone | caught: the old agent left running |
| 3b | **The old item is deleted only after that** | `…the_old_item_is_deleted_only_after_the_moved_store_is_verified` | **pass**: in the operation log, the moved store is verified before `old.delete`. Also: the agent stops before its data moves, and the key is copied before the store is verified | caught: the old item deleted before the moved store is verified |
| 3c | **A failure at each step leaves the old install untouched** | `…a_failure_at_any_step_leaves_the_old_install_untouched` | **pass**. The migration has 14 operations: `old.load`, `new.load`, `bootout`, removing the plist, verifying the old store, moving the folder, renaming the database, `new.store`, `new.load`, verifying the new store, `old.delete`, `old.load`, removing the stale socket, removing the app. The test makes each one fail in turn. Up to and including `old.delete`, the old install is identical afterwards: the plist's bytes, launchd's label, the folder's files, the lock and socket bytes, the store's events, the app and the old key; and there is no new key or new folder. After the point of no return, the new store is complete and the failure is a warning | caught: a failed step not undone |
| 3d | **When both stores exist, nothing is overwritten** | `…when_both_stores_exist_nothing_is_overwritten` | **pass**: refused before any step. The old agent is still loaded and was never booted out; both folders, both keys and both stores are as they were | caught: both stores exist, and the old one is moved anyway |
| 3e | **Running it twice is harmless** | `…running_it_twice_is_harmless` | **pass**: the second run finds nothing, and the new store and key are unchanged | — |
| 4 | **The plist** renders the new label, program path and log path, and nothing of the old name | `launchd::tests::the_plist_keeps_the_daemon_alive_at_login` | **pass**: the label is the bundle id; the program is `~/Applications/Kudu Dev.app/Contents/MacOS/kudu`; the log is in `~/Library/Logs/Kudu Dev/`; there's no old label, folder or display name in any case; `plutil -lint` passes | caught: the old label (and I2's KeepAlive mutation) |
| 5 | **Everything from I1 and I2 still passes**, the mutation check included | `cargo test --workspace` | **155 pass, 0 fail, 10 ignored** (I2: 132 and 10). Clippy (`-D warnings`) and `cargo fmt --check` are clean. The mutation check: 53/53 caught | — |
| 6 | **Budget smoke** after the rename | `kudu-budget` | **pass, unchanged within noise**. Daemon, 30 min under launchd: 0.036% of one core, 9.1 MB, 0.94 wakeups/s (I2: 0.038%, 9.2 MB, 0.91/s). Core alone: 0.048%, 4.9 MB (I1: 0.052%, 4.9 MB). Details below | the harness exits non-zero when a target is missed |

### Also proven

- **The migration's other refusals** (`it_refuses_what_it_cannot_finish_and_touches_nothing`):
  in each case nothing is touched.
  - a different key already in the new item;
  - the old store without its key;
  - an old login item that records into a store of its own (`--db`).
- **A key store that doesn't keep the key** (`a_store_the_new_key_cannot_open_is_never_handed_over`):
  every step is undone, and the new item is deleted again.
- **The same key already in the new item** is reused, not written again.
- **Only the agent and the app left** (data wiped earlier): both are removed, and a second run
  finds nothing.
- **`kudu status` names the old install** (`cli::status_names_the_old_install`). With a
  temporary home holding the old plist and app, it prints them; with an empty home it says
  nothing. It never reads the Keychain. Caught: the old install not named.
- **`kudu brand --shell` round-trips through a real shell** (`cli::brand_prints_every_name_for_scripts`):
  `/bin/sh` `eval`s it and gets `Kudu Dev.app` and the socket path back exactly, spaces
  included. `--json` matches.
- **The default store is named by the brand** (`paths::tests::the_default_store_is_named_by_the_brand`):
  `~/Library/Application Support/Kudu Dev/kudu.db` and `~/Library/Logs/Kudu Dev/daemon.log`.
- **The brand's own invariants** (5 unit tests):
  - Keychain service, label and native-messaging host are the bundle id;
  - dev and release share no machine name, so both can live on one Mac;
  - every env var has the prefix;
  - no new name reuses an old one.
- **The bundle script, unattended.** `KUDU_SIGN=adhoc scripts/bundle-macos.sh` builds
  `Kudu Dev.app` with `CFBundleIdentifier com.yourkudu.kudu.dev`, `CFBundleExecutable kudu`,
  `CFBundleName`/`CFBundleDisplayName Kudu Dev`, and signs it ad hoc with identifier
  `com.yourkudu.kudu.dev`. I re-ran it myself after the subagent: the bundle's own binary answers `kudu brand`. It was never signed with the dev certificate in this session (the certificate needs a dialog).
- **The renamed daemon under launchd** (the budget smoke). `kudu install` with a test label
  started it, and its status shows the new names. The help text says to tick "Kudu Dev" and
  names `~/Applications/Kudu Dev.app`.

## What is assumed and not yet proven

- **The real migration**, against the real Keychain and launchd. It never ran here, for two
  reasons: this session may not touch the Keychain, and **this Mac has no Solo Dev install**.
  At 16:00 I found no LaunchAgent `app.solo.dev` (neither loaded nor a plist), no
  `~/Library/Application Support/solo`, no `~/Library/Logs/solo` and no
  `~/Applications/Solo Dev.app`.
  - To see whether an old Keychain item existed, I ran `security find-generic-password -s solo`
    once, before reading the brief's rule closely. It reads the item's attributes, not its
    secret, and shows no dialog. It found nothing. That is the only time this session touched
    the Keychain, and it shouldn't have.
  - The tests prove the order, the undo and the refusals on real files, with the test key
    provider and a fake launchd.
  - **Assumed** about the real systems:
    - `launchctl bootout` stops the old daemon. The migration also waits up to 10 s for its
      store lock, and fails (and undoes everything) if it never comes.
    - Reading the old item from the new binary shows one Keychain dialog, in the foreground.
    - Deleting it may show another.
    - A deletion `SecItemDelete` reports as done really is done; it is read back to check.
- **Your first `kudu install` runs no migration**: nothing is there. If you install Solo Dev
  before then, it will migrate.
- **CI**: R1 isn't pushed, so nothing here has run on Windows, Linux or the CI Macs.
  - The Part 0 fix is unverified on Windows.
  - The migration is Unix-only. On Windows, a folder holding an open lock file can't be
    renamed, and the old install never existed there.
  - Both brand scans read `git ls-files` (GitHub's runners have git) and handle CRLF
    checkouts. The CRLF handling is tested here, but not on Windows itself.
- **The Windows names** (pipe, Credential Manager target) are defined and unit-tested, not wired.
  Until I3 wires the target, the Windows key provider keeps keyring's own target naming for the
  service `com.yourkudu.kudu.dev`. There are no Windows installs to break.
- **The release names** are defined and checked against each other, never built or installed.
- **The e2e tests and the in-process AppKit test** were not run: this session drives no UI.
  Their names (env vars, the e2e label, the notifications, the bundle's binary) changed and they
  compile. `scripts/e2e-macos.sh` runs them next.
- **Accessibility** for Kudu Dev is a new grant: the bundle id changed, so macOS sees a new
  app. It's on your checklist.

## Decisions I made

1. **Watcher names carry no product name** (`mac-app`, `mac-window`, `mac-afk`,
   `mac-system`, `core`, `ext-chrome`, `fixture-*`). They are stored in every bucket, so a
   branded name would make every future rename a data migration. The migration drops the old
   prefix (`LEGACY_WATCHER_PREFIX`) from a moved store's buckets, after the point of no return.
   Metrics read events by host and kind, so mixed names would have worked too. Thread names
   lost the product name for the same reason.
2. **Test 1 forbids the product's name in every form**, not only the brief's categories. The
   binary `kudu` is also the Linux release folder and the MCP release name, so a test can't tell
   them apart; one rule is easier to keep than a list. Code writes `kudu_brand::BIN`.
   - Allowed: crate identifiers (`kudu-core`, `kudu_core`, `CARGO_BIN_EXE_kudu`), and, in
     scripts only, `target/<profile>/kudu` to bootstrap.
   - Other brand values without the word (`daemon.lock`, the release signing identity, the old
     names) are forbidden too.
3. **Comments are not scanned by test 1.** That means Rust comments, and whole-line comments in
   scripts and the workflow. Code and comments must say the same things in docs, and the README
   names `KUDU_SIGN`. Test 2 does scan comments.
4. **Both scans read git's index (`git ls-files`)**, falling back to a walk without git. A stray
   untracked file appeared mid-session (below) and would have failed them. With the index, a new
   file counts once it's added.
5. **The dev signing identity is `LEGACY_SIGNING_IDENTITY`.** The table keeps your existing
   certificate, and test 2 allows the old name only in `LEGACY_*` constants. `DEV.signing_identity`
   points at it, and `kudu brand` prints it for the bundle script. The README no longer spells
   it; this report's checklist does.
6. **Release signing identity: `"Developer ID Application"`.** codesign matches the start of
   the certificate's name; the full name carries the team, which you'll have after enrolment.
7. **`ACTIVE` is a constant, not a cargo feature.** Switching to release is one line in
   `crates/brand`, made by the packaging session; no build flag goes untested meanwhile.
8. **The export format is a brand name** (`kudu-export`). Exports are files people keep.
9. **The Windows pipe includes the user** (`\\.\pipe\<bundle id>.<user>`): pipe names are
   machine-wide. The Credential Manager target is `<bundle id>:<account>`. Both are left for I3
   to wire.
10. **The migration refuses up front, touching nothing**, when it couldn't finish:
    - both data folders exist;
    - the old store's key is missing;
    - the new item holds a different key;
    - the old plist runs the daemon on another store.

    A refusal stops `kudu install`, so nothing is half-installed, and the message says how to
    resolve it.
11. **The point of no return is deleting the old item.** A re-created item would trust the new
    binary, not the old one, so the old install can't be restored after it. Steps 1 to 4 are
    undone on failure, newest first, stopping at the first undo that fails: starting the old
    agent with its data still moved would be worse. After the old item is deleted, the bucket
    rename, the stale socket and the app removal are only reported if they fail.
12. **The store is counted twice.** It is opened with the old key before it moves, and with the
    new item's key after. The event counts must match, and both opens run the integrity check.
    The first open also folds a killed daemon's WAL into the file before the move. Renaming the
    WAL with it is kept as a second line of defence.
13. **After the bootout, the migration waits for the old daemon's store lock**, up to 10 s, and
    holds it until the end. launchd's bootout may return before the daemon's last flush. I saw it happen here: just after `kudu uninstall` booted out the budget daemon, `launchctl print` still listed it for a moment.
14. **The migration runs only for the default store, label and Keychain account.** An install
    with `--db`, `--dev-key-file`, another account or another label skips it, so the e2e test
    and this session's budget daemon never touched it.
15. **The old log folder (`~/Library/Logs/<old>`) is left.** It holds no data and wasn't in the
    brief's list. Deleting it is on the checklist.
16. **`kudu status` names the old install in text output only.** It never reads the Keychain,
    so it can never prompt. The daemon's JSON status is unchanged.
17. **Test data that happened to contain the codename was replaced**: window titles became
    "widgets", a planted GitHub URL `acme/widgets`, an assertion's process `backup-script`.
    `scripts/__pycache__/*.pyc` was tracked (a compiled copy of a script, with the old names);
    I removed it, and git now ignores `__pycache__/`.
18. **Part 0 is its own commit, `9accd20`**, built on I2's tree with `git hash-object` and
    `git update-index`, and checked in a throwaway worktree. The R1 commit carries the same fix
    in renamed code.
19. **Subagents: two `mechanic-sonnet` runs on disjoint files**, briefed with the brand test's
    own list of violations: the Rust test, fixture and capture literals; and the scripts and
    docs. I read both diffs and fixed five things:
    - a header comment claiming the release signing identity;
    - a missing guard on `rm -rf "$DEST"`;
    - `brand_load` failures ignored in two scripts that run without `set -e`;
    - two wrapping issues.

    I wrote the brand crate, both scans, the migration, the CLI and daemon changes, the docs and
    this report.

## Budget numbers (this Mac)

The release build (thin LTO), measured from outside by `kudu-budget` on 14 October:
- **Someone was using the Mac**: input 0 s before the start, the Claude app and then Chrome
  frontmost.
- **No scripted switching**: this session drives no UI.
- **No Accessibility**: as in I2's hour, it isn't granted.

### The daemon, 30 minutes under launchd

A test label (`com.yourkudu.kudu.dev.budget`) on a scratch store with a dev key file, installed
by the release binary's `kudu install --allow-unbundled`, measured 16:55–17:25, then
uninstalled.

| | R1, 30 minutes | I2, 60 minutes | internal target | public promise |
|---|---|---|---|---|
| **CPU, average** | **0.036% of one core** (0.009% of the machine) | 0.038% | < 0.5% | < 1% |
| CPU per 5 s window | p50 0.035%, p95 0.051%, max 0.074% | p50 0.037%, p95 0.055%, max 0.095% | | |
| **memory** | **RSS p50 7.8 MB, p95 9.1 MB, max 9.1 MB**; footprint max 2.5 MB | RSS p50 6.0, p95 8.1, max 9.2 MB; footprint max 3.8 MB | < 30 MB | < 100 MB |
| **wakeups** | **0.94 a second** from interrupts, 0.30 of which woke the idle package; p95 per 5 s 1.20 | 0.91 (0.39), p95 1.17 | < 2/s | |
| writes | 650 SQLite pages, 21.7 a minute; OS physical writes 0 KB a minute | 23.7 a minute | | |

**Verdict: PASS**, and unchanged from I2 within noise.
- **CPU and wakeups** are within 0.002% of one core and 0.03 a second of I2.
- **Memory:** the maximum is the same. The median RSS is 1.8 MB higher, but the footprint
  (the daemon's own memory) is 1.3 MB lower. RSS also counts the shared framework pages
  resident in the process, which move with whatever else runs.
- **The half hour itself:** 22 app switches recorded and 25 events stored. 1,810 ticks, the
  longest gap 1.8 s, none late.

### The core alone, 2 minutes

`kudu-budget --duration 120`: one window heartbeat a second, 14 app switches a minute, browser
events, a flush every second.
- **CPU:** 0.048% of one core on average (p50 0.040%, p95 0.060%).
- **Memory:** RSS 4.9 MB.
- **Work:** 448 µs a second inside the child (p50).

I1 measured the same run at 0.052% and 4.9 MB. **PASS.**

Not measured, as in I2: the Accessibility share, and the other-apps comparison (it switches
apps). Both are on the checklist, after the grant.

## Dependencies and licences

No new third-party crate. `kudu-brand` has no dependencies; its tests use only the standard
library.

## My real-day checklist, for Kudu Dev

Do these in order on this Mac.

**Once, before installing** (each opens one dialog; that's expected now that you're there):

1. Let `codesign` use the dev certificate for good, so the Accessibility grant survives
   rebuilds. The certificate keeps its name, `solo dev`:
   ```sh
   cp /bin/ls /tmp/ls-sign && codesign -s "solo dev" -f /tmp/ls-sign
   ```
   In the dialog, enter your login password and choose **Always Allow**. Run it a second time:
   it must not ask again.

**Install** (from `~/solo`, in Terminal):

2. ```sh
   git pull   # if you pushed from elsewhere
   scripts/install-macos.sh
   alias kudu="$HOME/Applications/Kudu Dev.app/Contents/MacOS/kudu"
   ```
   It builds, signs with the dev certificate, installs `~/Applications/Kudu Dev.app`, and runs
   its `kudu install`.

   **The migration it will do.** Today there's no Solo Dev install on this Mac, so it does
   nothing and says nothing. If you installed Solo Dev since, it prints each step:
   - it stops `app.solo.dev` and removes its plist;
   - it moves `~/Library/Application Support/solo` to `…/Kudu Dev` and `solo.db` to `kudu.db`;
   - it copies the key. macOS asks whether `kudu` may use your confidential information stored
     in "solo": enter your password and choose **Allow**;
   - it opens the moved store with the new key and checks it;
   - it deletes the old Keychain item (macOS may ask again; allow it);
   - it removes `~/Applications/Solo Dev.app`.

   If it refuses (for example, both data folders exist), nothing has changed; it says why.

   Then macOS may ask whether `kudu` may use the item `com.yourkudu.kudu.dev`: enter your
   password and choose **Always Allow**. It ends with the daemon's status:
   `accessibility: NOT granted` is expected at this point.

**Accessibility, for Kudu Dev:**

3. System Preferences → Security & Privacy → Privacy → Accessibility → click the lock.
   - If **Solo Dev** is in the list, select it and click **−**. It no longer exists, and its
     grant doesn't carry over.
   - Tick **Kudu Dev** (if it isn't listed: **+**, then `~/Applications/Kudu Dev.app`).

   Within 30 s:
   ```sh
   kudu status      # accessibility: granted; no "OLD INSTALL" line
   kudu probe       # switch apps, open a document, type: app and window events appear
   ```
   Ctrl-C ends the probe. While you're here, check the rows in `docs/MACOS_SIGNALS.md`:
   - open a saved and an unsaved document in TextEdit, Preview, Word, Excel and PowerPoint;
   - note what the probe's window lines say (the path, `[edited]`, `[untitled]`).

**Work a normal day.** Nothing to do; `kudu status` any time.

4. **Lock and unlock once**: Ctrl-Cmd-Q, wait a minute, unlock. **Sleep and wake once**:
   Apple menu → Sleep, wait a minute, wake. Then `kudu timeline --day today` shows a `locked`
   and an `asleep` stretch.

**At night**, in Terminal:

5. ```sh
   kudu status > /tmp/kudu-status.txt
   PID=$(launchctl print gui/$(id -u)/com.yourkudu.kudu.dev | awk '$1 == "pid" {print $3; exit}')
   target/release/kudu-budget --pid $PID --duration 600 \
       --socket "$HOME/Library/Application Support/Kudu Dev/kudu.sock" --label "end of day, 10 min"
   kudu metrics --day today
   kudu timeline --day today | tail -40
   ```
   Paste all four outputs into `docs/dogfood.md` under today's date, with anything that annoyed
   you. If `target/release/kudu-budget` is missing, run `cargo build --release -p kudu-budget`
   first. The status's watcher line (ticks, longest gap, late ticks) is what the next session
   needs, to check the pulse and jitter assumptions.

6. **The tests that need the grants** (any evening, when you can leave the Mac for 5 minutes):
   1. Grant Terminal Accessibility too.
   2. Run `osascript -e 'tell application "TextEdit" to get name'`, and the same with
      `"Preview"`. Click OK each time.
   3. Run `scripts/e2e-macos.sh`, then `scripts/budget-macos.sh 60 15`, then
      `python3 scripts/other-apps-macos.py`.

   Each prints its numbers; paste them into `docs/dogfood.md` too.

7. If `~/Library/Logs/solo` exists, delete it: it held only the old daemon's log lines.

8. Push, so CI runs Part 0's Windows fix and R1.

To stop: `kudu uninstall` (the data stays) and `kudu wipe --yes` (data and key gone).

## What I3 (Windows) should start with

1. **Read CI first.** Check two runs:
   - **`9accd20`**: did the Windows build pass, and did the release budget build pass with
     Strawberry Perl, I2's `8a35e5c`?
   - **R1**: do the brand scans pass on a Windows checkout? They use `git ls-files` and handle
     CRLF.
2. **Wire the names from `crates/brand`**:
   - `ACTIVE.windows_pipe(<user SID>)` for the named pipe;
   - `ACTIVE.credential_target(account)` as the Windows key provider's explicit `target`
     modifier (`windows-native-keyring-store` takes one);
   - `paths::data_dir` already gives `%APPDATA%\Kudu Dev`.
3. **PowerShell scripts read the names from `kudu brand --json`.** The brand scan checks
   `.ps1` files like any script, and only `target\<profile>\kudu` may be spelled.
4. **An untracked `Claude outputs/kudu-setup.bat`** (a Windows dev-setup script) appeared in the
   repository folder at 16:29. Another session or you made it; I didn't touch or commit it. If
   it belongs in the repository, the brand scans will hold it to the same rules once it's added.
5. Then I2's list: the same watcher seams (`capture_macos::core::Os`), IPC over the named pipe
   with the same JSON lines, browsers failing closed, Office's saved flag through COM, and the
   planted tests in PowerShell.

## Out of scope, noted, not started

- Windows capture and its names (I3), and the extension and its native-messaging manifest (I4).
- Any UI or AI.
- Renaming the repository or the `~/solo` folder.
- A `kudu brand --legacy` view of the old names. I was tempted, but the session report and
  `crates/brand` already have them.

