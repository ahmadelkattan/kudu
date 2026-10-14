# Kudu — build session R1: the rename and the brand module

## Context
I'm building a local agent that understands how a person works across every app on their laptop. Its
codename was **solo**. Its name is now **Kudu** (yourkudu.com). Two promises decide whether anyone installs
it:
- **Safe:** nothing leaves the laptop by default.
- **Light:** the always-on part costs close to nothing in CPU, memory and battery.

**I1 and I2 are done** (`docs/sessions/`):
- The daemon records real use on this Mac under launchd: 0.038% of one core, 9.2 MB, 0.91 wakeups/s.
- 132 tests pass, and all 43 deliberate breakages are caught.
- Every name is still `solo`, and the names are spread across files. For example, `crates/daemon/src/launchd.rs`
  has `app.solo.dev`, and `crates/daemon/src/paths.rs` has `solo.db`, `solo.sock` and `Application Support/solo`.

**R1 renames everything a person sees or a machine keeps to Kudu.** It puts every such name in one brand
module, guarded by a test. It also moves an existing `Solo Dev` install over without losing its data. My
first real day with the daemon comes after this session, on `Kudu Dev.app`, so I grant Accessibility only
once.

This session is mostly mechanical. It doesn't drive the Mac's UI.

## Running unattended
I won't be watching this session.
- **Don't stop to ask.** Make the reasonable choice, write it under "Decisions I made" in the report, and
  carry on.
- **Nothing may wait on a dialog.**
  - Tests use the test key provider.
  - Builds made unattended are signed ad hoc (I2's `SOLO_SIGN=auto`, renamed `KUDU_SIGN=auto`).
  - Never read or write the real Keychain item from the session. The real migration runs when I run
    `kudu install`.
- **Never lock the screen, sleep the Mac or log out.**
- **If a `Solo Dev` daemon is running, leave it running.** Don't uninstall it, and don't touch its data:
  the new `kudu install` migrates it when I run it.
- **Stop only if** `claude/` or the I2 report is missing.
- Don't edit `claude/`; I keep those docs. Don't push and don't touch the remote.

## Read first (in `~/solo/`)
- `claude/SOLO_BUILD_PLAN.md`, especially the Naming section
- `docs/sessions/session_I2_mac_capture.md`, especially "Decisions I made" and "My real-day checklist"
- `README.md`, `docs/EVENTS.md`

## Part 0: CI
If `gh` is installed and signed in, read the latest run (`gh run list`, then `gh run view --log-failed`) and
fix whatever failed. I2's Windows Perl fix (`8a35e5c`) is still unverified. Commit the fixes; I push. If
there's no run since I2, say so and move on.

## Decisions already made (don't reopen them)

**1. The names.** Each lives once, in the brand module, with a dev and a release value. Only dev is used
until the alpha.

| name | dev | release |
|---|---|---|
| display name | Kudu Dev | Kudu |
| app bundle | `~/Applications/Kudu Dev.app` | `Kudu.app` |
| bundle id | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` |
| Keychain service, LaunchAgent label | same as the bundle id | same as the bundle id |
| data folder (macOS) | `~/Library/Application Support/Kudu Dev` | `…/Kudu` |
| logs (macOS) | `~/Library/Logs/Kudu Dev` | `…/Kudu` |
| data folder (Windows) | `%APPDATA%\Kudu Dev` | `%APPDATA%\Kudu` |
| data folder (Linux) | `$XDG_DATA_HOME/kudu-dev` | `…/kudu` |
| files | `kudu.db`, `kudu.sock`, `daemon.lock` | same |
| binary | `kudu` | `kudu` |
| env-var prefix | `KUDU_` | `KUDU_` |
| test notification names | `com.yourkudu.test.*` | n/a |
| future native-messaging host (I4) | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` |
| future MCP server name (I9) | `kudu-dev` | `kudu` |
| dev signing identity | `solo dev` (my existing certificate; it stays) | Developer ID, from the alpha |

**2. Code names.**
- Crates become `kudu-*`, with the same split as now.
- The binary is `kudu`, and the budget harness is `kudu-budget`.
- The repo and the `~/solo` folder keep their names for now.
- The session reports in `docs/sessions/` are history: leave them as written.

**3. The brand module.** It's a `crates/brand` crate with no dependencies, which the others import. It
holds:
- every value in the table above;
- the legacy `solo` values that the migration needs (`LEGACY_*`), and nothing else from the old name.

The Windows pipe name and the Credential Manager target for I3 are derived here too, from the bundle id.

## What to build
1. **`crates/brand`**, and every crate, script, plist template, test and the CI workflow switched to it.
   This includes `scripts/install-macos.sh`, the e2e and budget scripts, `KUDU_SIGN`, and the test
   notification names.
   - Scripts can't import Rust, so they read the names from the binary (for example
     `eval "$(kudu brand --shell)"`) instead of typing them out.
   - A script that runs before anything is built (the first install) may bootstrap with the binary name
     only.
2. **Migration from `Solo Dev`**, run by `kudu install` when it finds the old LaunchAgent (`app.solo.dev`),
   the old data folder or the old Keychain item. In order:
   1. Boot out the old agent and remove its plist.
   2. Move the old data folder to the new one if the new one doesn't exist yet, and rename `solo.db` to
      `kudu.db`. If both exist, leave both alone and say so.
   3. Copy the key from the old Keychain item to the new one in the foreground, where I can approve it.
   4. Open the store with the new key and check its integrity. **Only then** delete the old item.
   5. Remove `~/Applications/Solo Dev.app`.
   6. Print what it did, and that Accessibility must now be granted to **Kudu Dev**.

   If any step fails, stop and leave the old install working.
3. **`kudu status`** names the old install if it's still there.
4. **Docs:**
   - `README.md` and `docs/*.md` (except the session reports) use `kudu` and the new paths.
   - `docs/BRAND.md` lists every name, where it lands on a machine, and why each is costly to change after
     the alpha.

## The tests (this is the deliverable)
1. **No name outside the brand module.** A test scans every Rust string literal, script, plist template
   and workflow. It fails if any bundle id, label, Keychain service, folder name, socket or file name,
   env-var prefix or display name appears outside `crates/brand`. Crate and module identifiers are
   allowed.
2. **No `solo` left** in anything a person sees or a machine keeps. The only exceptions are the `LEGACY_*`
   constants and the session reports.
3. **Migration**, with the test key provider and temporary home directories:
   - the old store moves, the key moves, and the store opens and passes its integrity check;
   - the old item is deleted only after that;
   - a failure at each step leaves the old install untouched;
   - when both stores exist, nothing is overwritten;
   - running it twice is harmless.
4. **The plist** renders the new label, program path and log path, and nothing named solo.
5. **Everything from I1 and I2 still passes**, including the mutation check. Add mutations for the brand
   test and the migration order (for example, delete the old item before verifying the new one).
6. **Budget smoke** after the rename. The numbers must match I2's within noise.

## Rules
- **No secrets in source.**
- **Subagents:** up to three for disjoint files. Use `mechanic-sonnet` for the mechanical renames. You own
  the brand module, the migration and the brand test.
- **Out of scope:** Windows capture (I3), the extension (I4), any UI or AI, and renaming the repo or
  folder. Note anything you're tempted to start instead.

## Output
1. Committed code, with the README updated.
2. `docs/BRAND.md`.
3. **`docs/sessions/session_R1_kudu_rename.md`**:
   - **What is proven**, and how each test can fail.
   - **What is assumed**, including CI and the real Keychain migration.
   - **Decisions I made**, each with its reason.
   - **Budget numbers.**
   - **My real-day checklist, rewritten for Kudu Dev:**
     - `kudu install`, with the migration it will do;
     - remove the old Solo Dev entry from Accessibility and grant **Kudu Dev**;
     - then the rest of I2's checklist with the new commands and paths.
   - What I3 should start with.
