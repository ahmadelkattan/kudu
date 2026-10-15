# Events: buckets, heartbeats and what gets stored

This is the contract between watchers (I2 macOS, I3 Windows, I4 browser extension), the core
(`crates/core`) and the fixture generator (`crates/fixtures`). The metric definitions built on
top of it are in [METRICS.md](METRICS.md).

The model follows ActivityWatch's idea of buckets and heartbeats. The code is our own.

## Time

- Every timestamp is wall-clock UTC in milliseconds since the Unix epoch (`Ms = i64`).
- An event is an interval `[start, end]` with `end >= start`. Its duration is `end - start`.
- Local time (days, hours, working hours) is only computed by metrics, through a time-zone
  provider. Stored data is always UTC.

## Buckets

One bucket per kind, watcher and host. `BucketRef { kind, watcher, host, app }`.

| kind | what one event says | stored fields |
|---|---|---|
| `app` | this app was frontmost | `app_id`, `app_name` |
| `window` | this window was focused | `app_id`, `title`, `doc`, `url`, `domain`, `edited`, `untitled` |
| `afk` | the user was active / idle | `idle` |
| `system` | the machine was locked / asleep; the clock jumped | `state`, `value` (jump delta) |
| `browser` | this tab was active in this browser | `url`, `domain`, `title` |
| `calendar` | reserved for later; nothing writes it yet | — |

A browser bucket names the browser it lives in (`BucketRef.app`, e.g. `com.google.chrome`), so
browser time can be joined to the frontmost app without storing the app on every event. Its
watcher name is `ext-` and the browser's app id (`ext-com.google.chrome`): the store tells
buckets apart by kind, watcher and host, so each browser has its own.

### How the extension's tab becomes heartbeats (I4)

The extension reports only changes ([BROWSER_EXTENSION.md](BROWSER_EXTENSION.md)); the daemon
turns them into heartbeats:

- a report sends a heartbeat at once if that browser is the app in front, and at every 1 s
  tick after that while it stays in front;
- the browser is named by the native host from the OS, never by the extension;
- when another app comes to the front, the tab is no longer extended until the extension
  reports again (it does on every focus change), so a removed extension leaves the page hidden
  rather than stale;
- a report numbered lower than the last one of the same session is dropped (each arrives in
  its own host process);
- `none` (no tab the extension may see) stops the tab;
- a private tab is a browser observation with `private`, an excluded page one with `excluded`
  (`BrowserObs.excluded`), with no URL or title: both become excluded time.

Any heartbeat bucket can also hold **excluded** events: an interval with no app, title, URL or
reason. See [Privacy](#privacy).

## Stable ids

- **App id**: the macOS bundle id or the Windows executable name, ASCII-lowercased and trimmed
  (`com.Google.Chrome` → `com.google.chrome`, `EXCEL.EXE` → `excel.exe`). Never a display name.
- **Doc id**: the window's file path if it has one; otherwise the window's normalised URL;
  otherwise none. Paths are kept as given (case and separators) after redaction.
- **Normalised URL** (http and https only):
  1. lowercase the scheme and host;
  2. drop the user-info part (`user:pass@`) entirely;
  3. drop the port if it is the scheme's default (80, 443), keep it otherwise;
  4. drop the query (`?…`) and the fragment (`#…`): they often carry tokens;
  5. keep the path as given; an empty path becomes `/`;
  6. apply [redaction](#redaction) to the result.

  Other schemes (`chrome://`, `about:`, `file://`) keep `scheme:rest` with the query and fragment
  dropped, and have no domain. A URL that carries its content (`data:`, `blob:`,
  `javascript:`, `filesystem:`) keeps only its scheme.
- **Domain**: the normalised URL's host with one leading `www.` removed and no port.

## The heartbeat API

A heartbeat says "at instant `ts`, bucket B's state was D". Watchers send one each time they look
(about once a second) and immediately on a change. The core keeps one **open event** per heartbeat
bucket. Constants: **pulse** `P = 5 000 ms`, **jitter** `J = 1 000 ms`.

For a heartbeat `(B, ts, D)` after the privacy rules have turned the observation into stored data
`D`, with `L` the bucket's open event:

| case | condition | result |
|---|---|---|
| first | no open event | open `[ts, ts]` with `D` |
| paused, locked, asleep | capture paused, or the host is locked or asleep | dropped; nothing stored |
| clock went back | `ts < L.end - J` | close `L` as it is; open `[ts, ts]` with `D`; record a clock-jump marker |
| late duplicate | `L.end - J <= ts < L.end` | treated as `ts = L.end` |
| gap | `ts > L.end + P` | close `L` as it is; open `[ts, ts]` with `D` |
| same data | `D == L.data` | extend: `L.end = ts` |
| changed data | `D != L.data` | `L.end = ts`, close `L`; open `[ts, ts]` with `D` (a title-only change may fold instead: [Title churn](#title-churn-i4)) |

So: identical data within the pulse window extends the event; changed data closes the previous
event at the moment of the change and starts a new one; a gap longer than the pulse closes the
event at its last heartbeat, never across the gap. The one exception is a title that keeps
changing by itself, below.

### Title churn (I4)

Some titles change while the window stays the same: Claude Code draws a spinner in Terminal's
title that changes every second (`repo — ◐ task — …`, `◑`), chat apps count unread messages
(`(3) Slack | …`), copies show a percentage. On 15 Oct that wrote about 850 events an hour. Two
rules take it out, both conservative: **a change of app, document, URL or flag always splits at
once**, and so does a title change after a title that held.

**1. Normalisation** (`crates/core/src/privacy/title.rs`), applied to window and browser titles
before redaction. A title is read as words between separators (`—`, `–`, `-`, `|`, `·`, `•`,
`◂`, `▸`, `»`, `›`: Terminal joins its folder, task, job and size with `—` and `◂`). It removes:

| what | where | example |
|---|---|---|
| a word made only of spinner or progress glyphs: Braille dots (U+2800–28FF), circles `◐◑◒◓◔◕○●◌◜◝◞◟◠◡◴◵◶◷`, `◢◣◤◥`, Claude Code's stars `✢✣✤✥✳✶✷✸✹✺✻✼✽`, hourglasses `⌛⏳⧖⧗`, bars `▁…█ ▉…▏ ░▒▓ ▖…▟ ▰▱`; and a `·` or `•` that opens the title | first or last word of a part | `repo — ◐ task — claude` → `repo — task — claude`; `✳ Claude Code` → `Claude Code` |
| an unread counter: `(3)`, `(12+)`, `[3]` | first word of a part only | `(3) Slack \| #general` → `Slack \| #general` |
| a bare percentage: `45%`, `7.5%`, `(45%)`, `[100%]` | first or last word of a part | `Copying — 45%` → `Copying` |

A separator left at either end, or next to another, goes too. What stays: a glyph inside a
word (`●file.rs`) or between two words (`a ● b`); a counter at the end, which is how copies
are named (`report (1).xlsx` and `report (2).xlsx` stay two files); a percentage inside a
part (`Growth 45% plan`). Known cost: a page that really starts with a number in brackets
(`(30) Seconds to Mars`) loses it, the same way every time it's seen. Gmail's `Inbox (3)` keeps
its counter (it ends a part); it changes when mail arrives, minutes apart, not every second.
VS Code's `●` for an unsaved file is read by the watcher (the edited flag) before the core sees
the title.

**2. Folding** (`crates/core/src/heartbeat.rs`, `TITLE_SETTLE_MS` = 5 s), for what the list
doesn't know. It applies only when the new data differs from the open event's **by the title
alone** (window: same app, document, URL, domain, edited and untitled; tab: same URL):

| case | condition | result |
|---|---|---|
| a change after a title that held | the title last changed at least 5 s ago | split at once, as any change |
| a page's, document's or app's first title | the event began with a new page, document or app (not with a title change), and its title hasn't changed yet | split at once: a page loads, then its title arrives a moment later, and that title is the page's |
| a change while the title is still changing | the title last changed under 5 s ago, and the event began with a title change (or its title already changed once) | the event extends and keeps its title; the new title waits |
| the waiting title holds | seen again 5 s or more after it appeared | the event ends where the new title appeared; a new event starts there with it |
| back to the event's own title | before the other settled | the event extends; nothing waits |

So a spinner the list doesn't know becomes one event with its first frame's title, and when
the title settles the new title's event starts at the instant it first showed, not 5 s late.
(The store only moves a written event's ends, never its data, so a title is never rewritten
in place once written.)
A title that held under 5 s between two others (clicking through channels) is folded into the
one before. The fold never crosses a gap, a lock, a pause or a clock jump: those close the
event as before.

### How the macOS watcher stamps afk heartbeats (I2)

Idle starts after 5 minutes without input and is back-dated to the last input, but a heartbeat
can't move an event's end backwards (that reads as a clock jump). So the watcher stamps `afk`
heartbeats with what it knows, never with "now" alone:

- while active, the event extends to the last input only (or to now while an app holds a
  display-sleep assertion: a call or a video); during a pause it stops growing;
- when input resumes before the timeout, the pause was active time: the watcher sends
  heartbeats 4 s apart (under the pulse) from the event's end to the new input, so the event
  covers the pause without a gap;
- when the timeout passes, idle starts at the last input: an `idle` heartbeat there (a change),
  then heartbeats 4 s apart up to now.

Every afk timestamp it sends is at or after the previous one. Unlocking counts as activity;
after an unlock, a wake or a start nothing is stamped before that instant.

The Windows watcher (I3) stamps afk heartbeats the same way: it is the same code
(`crates/watcher`), with `GetLastInputInfo` for the last input.

Bucket watcher names on macOS: `mac-app`, `mac-window`, `mac-afk`, `mac-system`; on Windows:
`win-app`, `win-window`, `win-afk`, `win-system`. They carry no product name, so a rename never
touches stored data (docs/BRAND.md).

### System transitions

| transition | effect |
|---|---|
| `Lock` | every open heartbeat event is extended to `ts` if `L.end < ts <= L.end + P`, then closed; a `locked` event opens at `ts`; heartbeats are dropped until `Unlock` |
| `Unlock` | the `locked` event ends at `ts` |
| `Sleep` | same as `Lock`, with an `asleep` event; heartbeats are dropped until `Wake` |
| `Wake` | the `asleep` event ends at `ts` |
| `ClockJump { delta }` | every open heartbeat event closes (extended to `ts` only if `L.end < ts <= L.end + P`); a zero-length marker records `delta` |

`Unlock` without a `Lock`, and `Wake` without a `Sleep`, are ignored. Lock and sleep can overlap,
in either order: closing a Mac's lid sends `Sleep` and then `Lock` 1.5 s later; the Apple menu's
Sleep on a locked screen sends `Lock` first. The watcher sends `Wake` before an `Unlock` if its
wake notification never came (nobody unlocks a sleeping machine), so a missed wake can't stop
recording past the next unlock (docs/MACOS_SIGNALS.md).
While the host is locked or asleep the core stores nothing from watchers: a locked screen shows
nothing, so nothing is recorded.

`Recorder::tick(now)` extends an open `locked` event to `now`, so a crash while locked loses at
most the unflushed batch.

### Signals that share a timestamp

Watchers send signals in the order things happened. When a fixture or watcher has several signals
at the same instant, the order is: `Unlock`, `Wake`, `ClockJump`, then heartbeats, then `Lock`,
`Sleep`. (A heartbeat at the lock instant still belongs to the time before the lock.)

### Pause

`pause(until)` flushes, closes every open event (extended to the pause instant if
`L.end < ts <= L.end + P`) and drops every signal until `resume()` or `until`. Nothing is recorded while paused, not
even a marker. The pause survives a restart.

## Privacy

Applied to every observation before the heartbeat rules, so nothing excluded or unredacted ever
reaches the open event, the batch or the file.

### Exclusions → an excluded event

An observation becomes the data `Excluded` (no app, title, URL, path or reason) when:

- **app**: its app id is on the excluded-app list (default: password managers and keychains, see
  `crates/core/src/privacy/defaults.rs`), plus the user's additions; or
- **window**: its app id is excluded, or it is `private`, or its URL's domain is excluded; or
- **browser**: it is `private`, or the extension marked it `excluded`, or its URL's domain is
  excluded, or its URL is another extension's page (`chrome-extension:`, `moz-extension:` …:
  a password manager's vault, a wallet). Window URLs of other extensions' pages are excluded
  the same way.

A domain rule `d` matches a host equal to `d` or ending in `.d`. A rule `*.d` matches only hosts
ending in `.d` (for whole top-level domains such as `*.bank`). A rule `d.*` matches hosts whose
first label is `d` (for portals hosted under many domains, such as `mychart.*`). The default list
is banking and health; the user can add more.

Consecutive excluded heartbeats merge into one excluded event like any identical data, so
switching between two excluded apps is invisible. Excluded time is counted as time; nothing else
about it is kept.

Known limit: the `app` bucket still records the browser as frontmost while a private window is
focused; only the window and tab are excluded.

### Browsers fail closed (I2)

A `window` observation from a browser (the list in `crates/core/src/privacy/defaults.rs`:
Safari, Chrome, Edge, Brave, Arc, Firefox, Opera, Vivaldi and others, by bundle id and
executable name) never keeps its title, URL or path. After the private and exclusion checks
above (a private or excluded-domain window is still `Excluded`), it is stored as a window with
an empty title, no doc, no URL, no domain, and neither edited nor untitled: the time counts
under the browser, shown as "<browser> — page hidden". A window title can't be checked against
the domain rules or the private flag, so a bank page's title must never land through it.

A page's title and URL land only through the `browser` bucket, from the browser's own
extension (I4), which knows the URL (so the domain rules apply) and whether the window is
private. The macOS watcher doesn't even read a browser's window (no Accessibility call, no
observer), so this rule is enforced twice. An unknown browser is not on the list and is treated
like any app: add new ones to the list.

### Redaction

Applied to window titles and browser titles (after [title normalisation](#title-churn-i4)),
document paths and normalised URLs:

- **Email addresses** become `[email]`. An email is a local part of `A-Z a-z 0-9 . _ % + -`, an
  `@`, and a domain of `A-Z a-z 0-9 . -` labels whose last label is at least two letters.
- **Long digit runs** become `[number]`. A digit run is a maximal sequence of ASCII digits in which
  digits may be separated by a single space or a single hyphen (`4111 1111 1111 1111`,
  `4111-1111-1111-1111`, `415 555 0100`). It is masked when it holds 9 or more digits. Dates such
  as `2026-10-13` (8 digits) are kept.

## Storage

- SQLite encrypted with SQLCipher (AES-256-CBC, HMAC-SHA512 per page, 4 KiB pages). The key is a
  random 32-byte raw key, so no KDF runs at open. It lives in the OS keychain (macOS Keychain,
  Windows Credential Manager).
- WAL journal, `synchronous = NORMAL`, `secure_delete = ON`, `temp_store = MEMORY`.
- Schema changes go through numbered migrations recorded in `schema_version`. Schema 2 (I5)
  adds a mode to contexts, one `rules` table for contexts and activity types, the model's
  cached answers (keyed by a salted hash, never the item's text), labels and rejected
  suggestions ([CONTEXTS.md](CONTEXTS.md)).
- The recorder batches: heartbeats only change memory; `flush()` writes every new or changed
  event in one transaction. The daemon (I2) flushes every 5 s, and at once on lock, sleep,
  pause, quit and before any request that reads data. A crash loses at most the last 5 s.
- While the daemon runs, only it opens the store; the CLI talks to it through a Unix socket
  beside the database (mode 0600, in a 0700 directory, same-user peers only). Files are created
  with umask 077.
- On Windows (I3) the same JSON lines go over a named pipe, named for the user's SID (and, for
  a store other than the default one, for the store's path): its ACL lets in the user and SYSTEM
  only, it refuses remote clients, it can't be created while someone else serves the name, and
  the daemon checks every client's user SID. The client opens it at the identification level
  and refuses a pipe served by another user. One daemon per store is the same lock
  (`LockFileEx` on `daemon.lock`). The store lives in the user's profile (`%APPDATA%`), private
  to the user, SYSTEM and administrators.
