# The browser extension (I4)

Without it, a browser's time is recorded as the browser alone: "Google Chrome — page hidden".
Kudu never reads a browser's window title, because a title can't be checked against the private
flag or the excluded domains (EVENTS.md, "Browsers fail closed"). The extension tells Kudu which
tab is in front, from inside the browser, where both are known.

It is one Manifest V3 extension for Chrome, Edge, Brave and Arc (and Chromium and Chrome's other
channels), in [`extension/`](../extension), plain JavaScript with no build step. Firefox comes
later; Safari is I4b.

## What it reads, and what it sends

**It reads the tab in front: its address, its title, and whether its window is private.**
Nothing else. No page content, no history, no other tabs, no cookies, no form fields. It has no
content script, so it couldn't read a page if it tried.

For AI tools that means the chat's title, which the page puts in its tab ("Trip ideas –
Claude"), never the messages.

**It sends one of four things, and only when something changed:**

| the tab in front | what is sent |
|---|---|
| an ordinary page | its URL, its title, and its private flag (`false`) |
| a tab in a private (incognito) window | `private: true`, nothing else |
| a page on an excluded domain, or another extension's page (a password manager's vault) | `excluded: true`, nothing else |
| no tab it may see (no browser window in front, or an incognito window it isn't allowed in) | `none` |

Each message carries a random id for the browser session and a number, so the daemon can
drop one that arrives late. The browser's identity isn't in it: the native host reads that
from the OS (below).

**Where it goes:** to the native-messaging host, which is the `kudu` binary that is already
installed, then to the daemon's local socket (a named pipe on Windows), then into the
encrypted store. Nothing leaves the computer.

**It is event-driven.** The service worker wakes on a tab switch, on a change to the active
tab's URL or title, or on a window focus change. It sends one message if something changed,
then goes back to sleep. It never polls and sets no timers. While the browser is in front, the
daemon extends the last tab it heard of with its own 1-second tick, the same tick that drives
everything else.

**When the daemon is off,** it backs off quietly. After a failure it skips sending for 5 s, then
10 s, 20 s, 40 s, up to a minute, and tries again on the next event after that. It doesn't
retry on its own and writes nothing to the console. Measured with the daemon off: 12 tab
switches in 30 s made 3 attempts and no errors (e2e test 5).

### Privacy, twice

1. **In the extension, before anything leaves the browser** (`extension/privacy.js`):
   - an incognito tab becomes `private`;
   - a page whose host matches an exclusion rule becomes `excluded`. The rules are the
     defaults (banking, health) plus the user's own, fetched from the daemon. Each answer
     carries the rules' version, so a change is fetched at the next message;
   - another extension's page becomes `excluded`.

   The extension is not allowed in incognito windows by default. If a person allows it, it
   still sends only `private`.
2. **In the core, again, for whatever arrives** (`crates/core/src/privacy`, `service.rs`):
   - private and excluded reports become excluded time, and any URL or title that came with
     them is dropped;
   - a page report is checked against the same rules. A page that should have been dropped
     is refused, stored as excluded time, and counted in `kudu status` ("REFUSED").
     With a correct extension that count stays 0;
   - every URL is normalised: user-info, query and fragment dropped, emails and long numbers
     redacted. A `data:`, `blob:` or `javascript:` URL keeps only its scheme;
   - titles are normalised (spinners, unread counters: EVENTS.md, "Title churn") and redacted.

   So nothing depends on the extension alone. A page also carries the private flag, read
   separately from the private check, so the core would refuse a private page even if that
   check were skipped. A mutation proves it: with the check removed, test 2 fails on "REFUSED".

**What the extension stores in the browser:** its own IndexedDB holds the exclusion rules, the
back-off state and two counters. Never an address or a title: the last tab it sent is kept
only in memory, and is forgotten when the service worker sleeps.

## Permissions, and why each is needed

These sentences are written for the store listing:

| permission | why |
|---|---|
| `tabs` | To read the address and title of the tab in front, and whether its window is private, when you switch tabs or a page changes. Kudu shows your own time per site and per page from it, on this computer only. |
| `nativeMessaging` | To hand the tab's address and title to the Kudu app on this computer, which stores them encrypted on your disk. Nothing is sent over the internet. |

There is nothing else: no host permissions, no content scripts, no `storage` (IndexedDB needs no
permission), no `alarms`, no `webRequest`, no `scripting`. A test checks the manifest
(`native_host::tests::the_extension_id_is_the_one_its_manifest_key_gives`).

## Its id, and the key

The extension's id, `ipgmkjgdpdebnbibeegemffleikdpmcn`, is fixed by the public key in
`extension/manifest.json` (`"key"`): Chrome derives the id from the key's SHA-256. So the native
host's `allowed_origins` stays the same on every machine and every unpacked load. The id is
`kudu_brand::DEV.extension_id`, and a test derives it from the manifest's key and compares the
two. The release id comes with the store listing (Phase C).

**The private key is never committed.** It isn't needed to load the extension unpacked (only
to pack a `.crx`). It lives outside the repository's tracked files, in its `.private/` folder (mode
0700), which `.gitignore` excludes, and the pre-commit secret check refuses any `.pem` file and
any private-key block (`scripts/test-secret-check.sh` proves it).

`extension/brand.js` holds the native host's name. The file is generated
(`kudu brand --extension-js > extension/brand.js`) and a test keeps it equal to the brand.

## The native-messaging host

The browser starts `kudu` with the extension's origin as its first argument
(`chrome-extension://<id>/`). That is how the binary knows to run as the host
(`crates/daemon/src/native_host.rs`):

- It checks the origin against the brand's id (the browser already checked
  `allowed_origins`).
- It names the browser from the OS, never from the message. The process that started it is
  the browser: on macOS, its bundle id through LaunchServices, or from its executable's
  bundle when LaunchServices doesn't know it (a browser without a window). On Windows, the
  first ancestor that isn't `cmd.exe` (Chrome starts hosts through it).
- It relays each message to the daemon and writes the answer back: a 4-byte length in native
  byte order, then JSON, at most 64 KB.
- **It never opens the store or reads the Keychain.** With no daemon it answers
  `daemon_off`, and creates no file.

One message costs about 10 ms of CPU in the host, almost all of it the process starting
(`crates/cli/tests/native_host.rs`), and about 20 ms in the browser, which starts the host and
wakes the service worker. Measured over 30 minutes with a tab switch every 10 s and a title
change every 30 s, Chrome used 1.32% of one core with the extension and 1.07% without it
(session I4's report, "Budget"). At a tab switch or two a minute, that is under 0.1%.

## Where each browser keeps the host manifest

`kudu install` writes `<host>.json` (the host is `com.yourkudu.kudu.dev` for the dev build)
for each Chromium browser that is installed: its app is in `/Applications` or `~/Applications`,
or its profile folder has a `Local State` file. A folder alone doesn't count, because other
apps create these folders for browsers that aren't there. `kudu uninstall` removes the manifest
from every browser, installed or not (`crates/daemon/src/browsers.rs`).

**macOS** (in `~/Library/Application Support/`):

| browser | folder |
|---|---|
| Google Chrome | `Google/Chrome/NativeMessagingHosts/` |
| Chrome Beta, Dev, Canary | `Google/Chrome Beta/…`, `Google/Chrome Dev/…`, `Google/Chrome Canary/NativeMessagingHosts/` |
| Chromium | `Chromium/NativeMessagingHosts/` |
| Microsoft Edge | `Microsoft Edge/NativeMessagingHosts/` |
| Brave | `BraveSoftware/Brave-Browser/NativeMessagingHosts/` |
| Arc | `Arc/User Data/NativeMessagingHosts/`. Arc keeps its profile in `User Data`; this Mac had that folder already, made by another app's installer, which confirms the place. Arc itself wasn't installed here, so it isn't verified live |

A browser started with `--user-data-dir=DIR` reads `DIR/NativeMessagingHosts/` instead. That
is how the tests give their own Chrome a host without touching the user's folders.

**Windows** (the registry key's default value is the manifest's path, which is
`%LOCALAPPDATA%\Programs\Kudu Dev\<host>.json`, beside `kudu.exe`):

| browser | key under `HKCU\Software\` |
|---|---|
| Google Chrome (Beta, Dev, Canary: `Chrome Beta`, `Chrome Dev`, `Chrome SxS`) | `Google\Chrome\NativeMessagingHosts\<host>` |
| Chromium | `Chromium\NativeMessagingHosts\<host>` |
| Microsoft Edge | `Microsoft\Edge\NativeMessagingHosts\<host>` |
| Brave | `BraveSoftware\Brave-Browser\NativeMessagingHosts\<host>` |
| Arc | not known yet (I4w) |

On Windows a browser counts as installed when its `User Data` folder exists under
`%LOCALAPPDATA%`. The Windows code is built and unit-tested here; its live tests are I4w's.

## How to load it unpacked

1. Install or reinstall Kudu (`scripts/install-macos.sh`). It registers the host with every
   installed Chromium browser and prints which ones.
2. In the browser, open `chrome://extensions` (Edge: `edge://extensions`, Brave:
   `brave://extensions`, Arc: Extensions → Manage).
3. Turn on **Developer mode**.
4. **Load unpacked**, then choose the repository's `extension` folder.
5. Check: `kudu status` shows `browser extension: com.google.chrome (… reports …)` after a tab
   switch, and `kudu probe` shows `browser` lines as you switch tabs.

It declares Chrome 102 as its minimum. Everything it uses is older (a module service worker,
IndexedDB, Manifest V3's promise-returning `sendNativeMessage`), but it was tested only on
Chrome for Testing 150. An unpacked extension stays loaded across browser restarts. After you
pull a new version, click its reload button on that page.

## Joining with window time

A browser's own window events are always "page hidden" (an empty title, no URL). For the same
span, the instant's app is the browser and the extension's tab bucket for that browser covers it,
so the tab's URL, domain and title fill the window in (METRICS.md §1.3). Without the extension,
or once it stops reporting, the time stays "page hidden". Tested end to end (e2e test 6) and in
`segments::tests::a_browser_window_shows_its_tab_and_stays_hidden_without_one`.

The daemon keeps extending a browser's last tab only while that browser is in front, and only
until another app comes to the front. Then it waits for the extension's next report, which a
focus change always sends. So an extension that was disabled or removed leaves the page
hidden rather than stale.

## Tests

- `scripts/e2e-browser-macos.sh` runs the extension's own tests (`node --test`) and the six
  end-to-end tests. They use Chrome for Testing, headless, with a temporary profile, so they
  never take the focus and never touch the user's Chrome. The script downloads Chrome for
  Testing into `target/cft/` the first time (150, the last for macOS 12, on this Mac).
- `scripts/e2e-browser-macos.sh --budget 30` is the 30-minute budget run, with the extension
  and then without it.
- `crates/daemon/tests/browser.rs`: the daemon's side over its real socket.
- `crates/cli/tests/native_host.rs`: the real binary as the host.
