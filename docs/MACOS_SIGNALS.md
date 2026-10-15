# macOS signals: what the watcher reads, and which app gives which signal

The macOS watcher (`crates/capture-macos`) reads as little as it can, and only from the
frontmost app's focused window. This page records which signal works in which app, how each
row is known, and what is still unverified. Update it whenever an app is checked with the
Accessibility grant (`scripts/e2e-macos.sh` and the steps at the end).

## What is read, and when

| signal | source | when | needs |
|---|---|---|---|
| frontmost app | `NSWorkspace` activation notifications; `frontmostApplication` at start, unlock and wake | on every switch | nothing |
| focused window | `AXFocusedWindow` of the app | on activation; after an `AXFocusedWindowChanged` or `AXTitleChanged` notification (read on the next tick, so a burst costs one read); every 5th tick as a fallback | Accessibility |
| title | `AXTitle` of that window | same | Accessibility |
| document | `AXDocument` of that window: a `file://` URL, kept as a path; any other scheme is dropped | same | Accessibility |
| edited | `AXEdited` of the window's close button (AppKit's `isDocumentEdited`); then `AXEdited` on the window; then a leading `●` (VS Code family only); then a trailing `— Edited` in the system's language | same | Accessibility |
| untitled | no `AXDocument`, and a title in the app's pattern for new documents (below) | same | Accessibility |
| idle | `CGEventSourceSecondsSinceLastEventType` (combined session state, any input), on the 1 s tick | every tick | nothing |
| a call or a video | `IOPMCopyAssertionsByProcess`: a display-sleep assertion held by an app (or on an app's behalf), not a keep-awake tool or a script's headless browser | only when input is older than the 5-minute timeout | nothing |
| lock | `com.apple.screenIsLocked` / `screenIsUnlocked`; the session dictionary's `CGSSessionScreenIsLocked` at start and every 30 ticks | on change | nothing |
| fast user switching | `NSWorkspace` session resign/become active (treated as lock/unlock) | on change | nothing |
| sleep | `NSWorkspace` `willSleep` / `didWake`; an unlock notification while asleep ends the sleep (a missed `didWake`) | on change | nothing |
| clock jumps | wall clock against `CLOCK_MONOTONIC` (which counts through sleep), each tick; ≥ 2 s is a jump | every tick | nothing |

## Sleep and lock on a real day (14–15 Oct, from the store and `pmset -g log`)

Kudu Dev ran under launchd from 14 Oct 19:58. The Mac slept twice, both times by closing the lid
(`Clamshell Sleep`), and turned only its display off four more times (sleep was held off by
`caffeinate` and the Claude app; `pmset -g` said so). Every one was recorded:

| what happened (OS log) | recorded | delay |
|---|---|---|
| 20:12:01 lid closed, display off; sleep notifications 20:12:16; asleep about 20:12:34 | `asleep` from 20:12:02.880, `locked` from 20:12:04.408 | `willSleep` 1.9 s after the lid; the lock 1.5 s after `willSleep` |
| 22:26:40 woken (lid opened) | `asleep` until 22:26:44.016, then `locked` until 22:26:58.361 | `didWake` 3.4 s after the wake; the unlock 14.3 s after it |
| 23:58:49, 00:57:07, 01:12:18, 04:38:09 display off (no sleep) | `locked` from 15 s later each time (when the screen locked), until the unlock | — |
| 07:51:11 lid closed; 13:08:41 woken | `asleep` 07:51:13.336–13:08:43.545, `locked` from 07:51:14.240 to 13:08:46.643 | 2.2 s and 2.5 s |

So on a lid close **the sleep comes first and the lock second**, the reverse of the Apple menu
order (lock, display, sleep). The timer keeps ticking for about half a minute after `willSleep`,
until every app has acknowledged it (apsd took 17 s): those ticks record nothing. The watcher's
longest tick gap that night, 2 h 14 m 06 s, ran from the last of them to the wake, exactly the
sleep. `kudu status` now splits gaps across a sleep from gaps while awake, so a gap that long can
no longer look like a missed sleep. While awake the longest gap was 6.7 s, once, 11 s after the
5-hour sleep ended (the Mac catching up): the only untracked hole in 17 hours.

`watcher` tests replay both orders (`the_real_lid_close_sleep_then_lock_then_wake_then_unlock`,
`locked_then_asleep_then_awake_then_unlocked`), a dark wake (ticks, no `didWake`, nobody there:
nothing recorded) and a missed `didWake` (`a_missed_wake_ends_at_the_unlock`); the core replays the
lid close through the store and the metrics (`a_real_lid_close_is_asleep_then_locked_then_active`).

**Never read:** anything below the focused window (no tree walks, no web content), any window
of a browser (Safari, Chrome, Edge, Brave, Arc, Firefox, Opera, Vivaldi and the others in
`crates/core/src/privacy/defaults.rs`) or of an excluded app. No AX observer is registered on
those apps. Nothing is ever *set*: in particular never `AXEnhancedUserInterface` or
`AXManualAccessibility`, which switch Chrome and Electron apps into a heavier accessibility
mode. Every AX call times out after 0.5 s, and an app that times out isn't asked again for
10 s (unless it is activated).

**Untitled patterns.** AppKit document apps (TextEdit, Preview, Pages, Keynote, Numbers, and
Office, whose documents are NSDocument subclasses) title a new document with AppKit's own
"Untitled" (`Document.strings`, key `Untitled`), numbered "Untitled 2"; the watcher reads that
word from AppKit in the user's language at start, plus English. VS Code and its forks use
"Untitled-N"; Office uses "Document1", "Book1", "Presentation1" (English names only, for now).

## Per app

How each row is known:

- **live (AppKit)**: proven on this Mac by `crates/capture-macos/tests/appkit_live.rs`, which
  drives real NSDocument windows through the real watcher, AX calls and observers (a process
  may always read its own windows, so no grant is needed). That is the code path TextEdit and
  the other NSDocument apps use.
- **declared**: the app's `Info.plist` declares NSDocument classes (`CFBundleDocumentTypes` →
  `NSDocumentClass`), so AppKit, not the app, produces `AXDocument` and the close button's
  `AXEdited`.
- **expected**: from the app's documented behaviour; **not verified** until the run with the
  grant (below).

On this Mac (macOS 12.7.6), 13 October 2026. Accessibility was not granted to the session's
terminal, so no other app's window could be read: every row except the AppKit one is
**unverified live**.

| app | bundle id | installed | document path | edited | untitled | how known |
|---|---|---|---|---|---|---|
| AppKit NSDocument (the test fixture) | the test process | — | `AXDocument` ✓ | close button `AXEdited` ✓ (`AXTitle` carries no "— Edited") | "Untitled" from AppKit ✓ | **live (AppKit)**: untitled → edited → saved (path, redacted) → edited → closed |
| TextEdit | `com.apple.TextEdit` | yes, 1.17 | `AXDocument` | close button | "Untitled", "Untitled 2" | declared (`NSDocumentClass` `Document`) + live (AppKit) code path; e2e test 2 ready, skipped (no grant) |
| Preview | `com.apple.Preview` | yes, 11.0 | `AXDocument` | close button | rarely untitled (new from clipboard: "Untitled") | declared (`PVPDFPageContainer`, `PVImageContainer`, …); e2e test 2 (PDF fixture) ready, skipped |
| Pages / Keynote / Numbers | `com.apple.iWork.Pages` … | not installed | `AXDocument` | close button | "Untitled" | expected |
| Microsoft Word | `com.microsoft.Word` | yes, 16.89 | `AXDocument` | close button | "Document1" | declared (`WDDocument`); expected |
| Microsoft Excel | `com.microsoft.Excel` | yes, 16.89.1 | `AXDocument` | close button | "Book1" | declared (`XLWorkbookDocument`); expected |
| Microsoft PowerPoint | `com.microsoft.Powerpoint` | yes, 16.89.1 | `AXDocument` | close button | "Presentation1" | declared (`PPTDocument`); expected |
| VS Code | `com.microsoft.VSCode` | not installed | `AXDocument` (Electron's represented file, the active editor) | close button (`setDocumentEdited`) or "●" in the title | "Untitled-1" | expected |
| Cursor | `com.todesktop.230313mzl4w4u92` | not installed | as VS Code | as VS Code | as VS Code | expected |
| Notes | `com.apple.Notes` | yes, 4.9 | none (notes aren't files) | none | never | declared (no NSDocument classes): title only, e.g. the folder |
| Finder | `com.apple.finder` | yes | none or a folder URL | none | never | expected |
| Claude (desktop) | `com.anthropic.claudefordesktop` | yes | none | — | — | **live (real day)**: the title is always "Claude", whatever the conversation. Electron: no deeper read (it would switch it into its heavy accessibility mode) |
| Terminal | `com.apple.Terminal` | yes | the working folder (`AXDocument` is a `file://` folder URL) | — | — | **live (real day)**: `/Users/…/<repo>` |
| Sublime Text 4 | `com.sublimetext.4` | yes | `AXDocument` ✓ | — | — | **live (real day)**: the open file's path |
| Excel | `com.microsoft.Excel` | yes | `AXDocument` ✓ | (not shown by the timeline) | (blank title between windows) | **live (real day)**: `.xlsx` and `.csv` paths |
| Finder | `com.apple.finder` | yes | none | — | — | **live (real day)**: the folder's name as the title, "Quick Look", or empty |
| AnyDesk | `com.philandro.anydesk` | yes | none | — | — | **live (real day)**: "New Session", or the remote desk's id (redacted to `[number]`) |
| Safari, Chrome and the other browsers | `com.apple.Safari`, `com.google.Chrome`, … | Safari, Chrome, Firefox | **never read** | — | — | **live**: e2e test 4 (Chrome page with a planted title) and `appkit_live` (a skipped window is never read) |
| Safe Exam Browser, Respondus LockDown Browser | `org.safeexambrowser.safeexambrowser`, `com.respondus.lockdownbrowser` | Safe Exam Browser | **never read** (added after it was frontmost during the first real hour) | — | — | on the browser list |
| Keychain Access, password managers | `com.apple.keychainaccess`, … | Keychain Access | **never read** | — | — | **live**: e2e test 3 |

## To fill the unverified rows

1. Grant Accessibility to the terminal app (System Preferences → Security & Privacy → Privacy →
   Accessibility), and approve Automation of TextEdit and Preview once (README).
2. Run `scripts/e2e-macos.sh`: test 2 drives TextEdit (new, typed, saved, typed, closed) and
   Preview (a PDF), test 5 a planted file name.
3. For the other apps: open a saved and an unsaved document in each, run `kudu probe --all`, and
   note what the window events say (`doc`, `[edited]`, `[untitled]`). Record each result in the
   table with the date and the app's version.
