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
browser time can be joined to the frontmost app without storing the app on every event.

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
  dropped, and have no domain.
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
| changed data | `D != L.data` | `L.end = ts`, close `L`; open `[ts, ts]` with `D` |

So: identical data within the pulse window extends the event; changed data closes the previous
event at the moment of the change and starts a new one; a gap longer than the pulse closes the
event at its last heartbeat, never across the gap.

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
- **browser**: it is `private`, or its URL's domain is excluded.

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

Applied to window titles, browser titles, document paths and normalised URLs:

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
- Schema changes go through numbered migrations recorded in `schema_version`.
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
