# Names: where each lands, and what changing it costs

Every name Kudu leaves on a machine or shows a person is defined once, in
[`crates/brand/src/lib.rs`](../crates/brand/src/lib.rs), with a dev value and a release value.
Every crate uses `kudu_brand::ACTIVE`, which is the dev set until the alpha. Scripts read the
names from the binary (`kudu brand --shell`, `kudu brand --json`). Two tests keep it that way
(see "The rules" below).

**Once the alpha is installed, a name is expensive in one of three ways.** It can lose people's
data or keys (the data folder, the Keychain service). It can make every user repeat a grant
(the bundle id and signing identity, which the Accessibility grant is tied to). Or it can break
something outside the app that names it (a browser extension's host, an AI client's MCP
config, people's aliases and scripts). The last column says which.

## The names

| name | in `kudu_brand` | dev | release | where it lands on a machine | why it is costly to change after the alpha |
|---|---|---|---|---|---|
| display name | `display_name` | `Kudu Dev` | `Kudu` | Finder, the Accessibility list, the Keychain's "… wants to use your confidential information" dialog, `CFBundleName` and `CFBundleDisplayName` | The least costly here: macOS ties the grant to the bundle id and signature, not to this. But it is the name people look for in the Accessibility list and in Keychain dialogs, so a change makes them think a different app is asking. Screenshots and support text name it too. |
| app bundle | `app_bundle` | `~/Applications/Kudu Dev.app` | `Kudu.app` (the installer picks the folder) | the folder people open; the binary's path in the login item's plist | The login item runs the binary by its path inside the bundle. A renamed bundle leaves that plist pointing at nothing until the installer rewrites it. It can also add a second entry to the Accessibility list. |
| bundle id | `bundle_id` | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` | `CFBundleIdentifier`, `codesign --identifier`, the Accessibility (TCC) database, notarisation, the Developer account's App ID | **Users would grant Accessibility again.** macOS keys the grant on the identifier and the code signature, so a new id is a new app to it. App IDs can't be renamed in the Developer account. The three names below are the same string. |
| Keychain service | `keychain_service()` (= bundle id) | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` | the login Keychain's generic password that holds the database key (account `default`) | **The key is the only way into the encrypted store.** A new service needs a migration that copies the key, and macOS asks each user to allow it (this is what R1's migration does). Without that migration, every store becomes unreadable. |
| LaunchAgent label | `launchd_label()` (= bundle id) | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` | `~/Library/LaunchAgents/<label>.plist` and launchd's job | A new label leaves the old job running beside the new one, so two daemons record, unless the installer stops the old one first. |
| native-messaging host (I4) | `native_messaging_host()` (= bundle id) | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` | each browser's `NativeMessagingHosts/<host>.json`, and the extension's `connectNative` call | The published extension names the host. A change needs an extension store update and a new manifest on every machine at the same time; until both land, the extension is silent. |
| data folder, macOS | `folder` | `~/Library/Application Support/Kudu Dev` | `~/Library/Application Support/Kudu` | the database, its WAL, the socket and the lock | **It holds every user's history.** A rename is a data move (R1's migration), and a move that goes wrong loses data. |
| logs, macOS | `folder` | `~/Library/Logs/Kudu Dev/daemon.log` | `~/Library/Logs/Kudu/daemon.log` | launchd's `StandardOutPath` and `StandardErrorPath` | Cheap: operational lines only. The plist and any support instructions name the path. |
| data folder, Windows (I3) | `folder` | `%APPDATA%\Kudu Dev` | `%APPDATA%\Kudu` | the database and the lock | Same as on macOS. |
| data folder, Linux | `folder_linux` | `$XDG_DATA_HOME/kudu-dev` (else `~/.local/share/kudu-dev`) | `…/kudu` | CI only, for now | Same, once anyone runs it. |
| database, socket, lock | `DB_FILE`, `SOCKET_FILE`, `LOCK_FILE` | `kudu.db`, `kudu.sock`, `daemon.lock` | the same | the data folder | The database's name carries its WAL (`kudu.db-wal`), so a rename must move both while nothing has the store open. The socket's path is shared by every CLI version and, from I4, the native-messaging host, so they must all agree on it. |
| log file | `LOG_FILE` | `daemon.log` | the same | the log folder | Cheap. |
| binary | `BIN` | `kudu` | `kudu` | `Contents/MacOS/kudu`, `CFBundleExecutable`, the command people type | People's aliases and scripts, and every AI client's MCP config (I9), run it by name. |
| env-var prefix | `ENV_PREFIX`, `ENV_DB`, `ENV_DEV_KEY_FILE`, `env_var()` | `KUDU_` | the same | people's shells, CI, the test harnesses (`KUDU_DB`, `KUDU_SIGN`, `KUDU_E2E_BIN` …) | A script that sets the old name does nothing, silently. |
| export format | `EXPORT_FORMAT` | `kudu-export` | the same | the `format` field of every `kudu export` file | People keep their exports. Any future import has to accept every tag ever written. |
| test notifications | `TEST_NOTIFICATION_PREFIX`, `TEST_SCREEN_LOCKED`, `TEST_SCREEN_UNLOCKED` | `com.yourkudu.test.*` | none (tests only) | distributed notifications the e2e tests post; the daemon observes them only with `--test-notifications` | Cheap: tests only. |
| MCP server (I9) | `mcp_server` | `kudu-dev` | `kudu` | each AI client's MCP config (Claude Desktop, Claude Code, Cursor, Codex) | People paste it into their clients' configs. A rename breaks every configured client until each one is edited by hand. |
| Windows pipe (I3) | `windows_pipe(user)` | `\\.\pipe\com.yourkudu.kudu.dev.<user SID>` | `\\.\pipe\com.yourkudu.kudu.<user SID>` | the daemon's named pipe (machine-wide, so the user is part of it). A store other than the default one (`--db`, tests) adds a tag of its path: `…<SID>.<16 hex digits>` | Every CLI, the native-messaging host and the MCP server connect to it, so their versions must agree. |
| Credential Manager target (I3) | `credential_target(account)` | `com.yourkudu.kudu.dev:default` | `com.yourkudu.kudu:default` | Windows Credential Manager, a generic credential persisted on this machine only (never roamed) | Like the Keychain service: the key to every store on Windows. |
| Windows login item (I3) | `windows_run_value()` (= bundle id) | `com.yourkudu.kudu.dev` | `com.yourkudu.kudu` | a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (Task Manager's startup apps list it) | Like the LaunchAgent label: a new name leaves the old value starting a second supervisor unless the installer removes it. |
| Windows install folder (I3) | `folder` | `%LOCALAPPDATA%\Programs\Kudu Dev\kudu.exe` | `…\Programs\Kudu\kudu.exe` | the binary the login item runs | The Run value names the path. |
| Windows log (I3) | `folder`, `LOG_FILE` | `%LOCALAPPDATA%\Kudu Dev\daemon.log` (rotated at 1 MB to `daemon.log.1`) | `%LOCALAPPDATA%\Kudu\daemon.log` | the supervisor writes the daemon's stderr there | Cheap. |
| Windows watcher window class (I3) | `windows_window_class()` | `com.yourkudu.kudu.dev.watcher` | `com.yourkudu.kudu.watcher` | the class of the watcher's message-only window; the e2e tests find a daemon's window by it to post lock and sleep messages to it alone | Cheap: tests only rely on it. |
| signing identity | `signing_identity` | the self-signed dev certificate made before the rename (`LEGACY_SIGNING_IDENTITY`; `kudu brand` prints it) | `Developer ID Application` (from the alpha) | `codesign -s` | The designated requirement (identity and bundle id) is what the Accessibility grant and the Keychain item's access list trust. A new identity means granting Accessibility again and approving the Keychain again. The dev certificate keeps its old name for that reason. |

`ACTIVE` switches to `RELEASE` for the alpha's packaging: one line in `crates/brand/src/lib.rs`.
The two sets never share a machine name (a unit test checks this). So a dev build and the
release can live on one Mac without sharing a key, a store, a login item or an Accessibility
grant.

## Deliberately not names

- **Watcher names**, stored in every bucket: `mac-app`, `mac-window`, `mac-afk`,
  `mac-system`, `core`, `ext-chrome`, and so on. They carry no product name, so no future rename
  touches stored data. A store written before the rename keeps working as it is; the migration
  also drops the old prefix (`LEGACY_WATCHER_PREFIX`) from its buckets.
- **Thread names** (`recorder`, `socket`, `client`, `signals`): they show in Activity Monitor's
  samples and in crash reports, under the binary's own name.
- **The repository and the folder it's cloned into** keep the codename for now. GitHub
  redirects if the repository is renamed later.

## The old names

The dev install made under the codename is moved over by `kudu install`
(`crates/daemon/src/migrate.rs`). It does six steps, in order:

1. Stop the old login item and remove its plist.
2. Move the old data folder to `Kudu Dev` (only if that doesn't exist yet), and rename the
   database and its WAL.
3. Copy the key to the new Keychain item, in the foreground.
4. Open the store with the key read back from the new item. Check its integrity and that it
   holds every event it held before. **Only then** delete the old Keychain item.
5. Remove the old app.
6. Report what it did.

It refuses, touching nothing, when it couldn't finish. A failure in steps 1 to 4 undoes the
earlier steps. Deleting the old item is the point of no return, so a failure after it is only
reported. `kudu status` names the old install while any of it is left, without reading the
Keychain.

The old names are the `LEGACY_*` constants in `crates/brand`. That is the only place they
appear, apart from the session reports in `docs/sessions/`, which are history.

## The rules, and the tests that hold them

`cargo test -p kudu-brand` runs both scans (`crates/brand/tests/names.rs`):

1. **No name outside `crates/brand`.** It checks every Rust string literal outside the crate,
   and every line of every script, workflow and plist template except whole-line comments.
   - The product's name may appear in no form: bundle id, label, Keychain service, folder,
     file, env-var prefix, display name, binary or test notification. Nor may any other value
     in `kudu_brand::all()`, such as `daemon.lock`, the release signing identity or the old
     names.
   - **Allowed:** workspace crate names (`-p kudu-core`, `kudu_daemon::…`,
     `env!("CARGO_BIN_EXE_kudu")`). A script may also write `target/<profile>/kudu`, the
     binary it must build before it can ask for names.
   - The scanner is a small Rust lexer. It knows comments, raw and byte strings, char literals
     and lifetimes, and it has its own tests.
2. **No old name anywhere a person or a machine sees it.** It checks every file in the
   repository (code, comments, docs, scripts, the lockfile) and every file name, in any case:
   `x`, `X_DB`, `X Dev`, `app.x.dev`.
   - **Excepted:** the `LEGACY_*` definitions, `docs/sessions/` and `claude/`.

Both are in the mutation check (`scripts/mutation-check.py`): a name typed into a crate, and
the old name left in a message, must each make them fail.

**Adding a name:**
1. Add it to `Names` (if dev and release differ) or as a constant, and to `all()`.
2. Use it from code through `kudu_brand`.
3. If a script needs it, add a `BRAND_*` line in `kudu brand` (`crates/cli/src/main.rs`,
   `brand_vars`).
4. Add a row here.

## In scripts

```sh
source scripts/brand.sh
cargo build -q -p kudu-cli
brand_load target/debug/kudu            # BRAND_BIN, BRAND_APP, BRAND_BUNDLE_ID, BRAND_SOCKET, …
MODE=$(brand_env SIGN auto)             # the product's env var SIGN, or "auto"
brand_export E2E_BIN "$PWD/target/debug/$BRAND_BIN"
```

Python reads `kudu brand --json`. `kudu brand` with no flag prints the same table for people.
