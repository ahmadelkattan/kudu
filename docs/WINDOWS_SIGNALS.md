# Windows signals: what the watcher reads, and which app gives which signal

The Windows watcher (`crates/capture-windows`, on the shared design in `crates/watcher`) reads
as little as it can, and only from the foreground window. This page records which signal works
in which app, how each row is known, and what is still unverified. Update it whenever an app is
checked (`scripts\e2e-windows.ps1`, or `kudu probe --all` by hand).

## What is read, and when

| signal | source | when | needs |
|---|---|---|---|
| foreground app | `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`, out of context (no DLL in any process); the window's process through `GetWindowThreadProcessId` → `QueryFullProcessImageNameW`; a store app's real process behind `ApplicationFrameHost.exe` (its `CoreWindow` child) | on every switch; `GetForegroundWindow` at start, unlock and wake | nothing |
| app id | the executable's file name, lowercased (`winword.exe`) | with the app | nothing |
| app name | the executable's `FileDescription` (version resource, cached per path), else the file name | with the app | nothing |
| title | `GetWindowTextW` of the foreground window | on activation; after an `EVENT_OBJECT_NAMECHANGE` on that window's own caption (hooked for the foreground app's process only, read on the next tick, so a burst costs one read); every 5th tick as a fallback | nothing |
| document, edited, untitled (Office) | the document of that window through Office's object model: `AccessibleObjectFromWindow(OBJID_NATIVEOM)` on the document pane (`_WwG`, `EXCEL7`, `mdiClass`), then Word's `Window.Document`, Excel's `Application.ActiveWorkbook`, PowerPoint's `DocumentWindow.Presentation`: `FullName`, `Path`, `Saved` | with the title; on its own COM thread with a 0.5 s timeout, a 10 s back-off after a timeout or error, never queued | Office |
| edited, untitled (others) | the caption: a leading `*` (Notepad, Notepad++), a leading `●` (VS Code and its forks); the app's name for a new document | with the title | nothing |
| idle | `GetLastInputInfo` (any keyboard or mouse input in the session) on the 1 s tick | every tick | nothing |
| a call or a video | `CallNtPowerInformation(SystemExecutionState)`: `ES_DISPLAY_REQUIRED` set by any process — but not while a screen saver has the screen | only when input is older than the 5-minute timeout | nothing |
| screen saver | `SPI_GETSCREENSAVERRUNNING`, or the input desktop named `Screen-saver` (`OpenInputDesktop`) | with the call-or-video check | nothing |
| lock | `WTSRegisterSessionNotification` (`WTS_SESSION_LOCK` / `UNLOCK`); `WTSQuerySessionInformation(WTSSessionInfoEx)` at start and every 30 ticks | on change | nothing |
| fast user switching, remote sessions | `WTS_CONSOLE_DISCONNECT` / `CONNECT`, `WTS_REMOTE_DISCONNECT` / `CONNECT` (treated as lock and unlock) | on change | nothing |
| log off | `WTS_SESSION_LOGOFF`: the daemon flushes and stops | on change | nothing |
| sleep | suspend and resume (`RegisterSuspendResumeNotification`, a callback); the console display state (`GUID_CONSOLE_DISPLAY_STATE`, a callback): asleep = suspended or display off | on change; the display state also at registration | nothing |
| clock jumps | wall clock against `GetTickCount64` (counts through sleep and hibernation); ≥ 2 s is a jump | every tick | nothing |

**Never read:** anything below the foreground window's caption (no UI Automation, no MSAA tree,
no `WM_GETOBJECT` to any window), any window of a browser (Edge, Chrome, Firefox, Brave, Opera,
Vivaldi and the others in `crates/core/src/privacy/defaults.rs`) or of an excluded app (password
managers, Windows' credential prompt): their caption is never asked for, and no title hook is set
on their process. No keyboard or mouse hook (`SetWindowsHookEx`) at all. Office's object model
is the one exception to "the caption only", and it is asked only about the foreground window's
own document.

**Why no UI Automation:** a UIA or MSAA client asking a Chromium or Electron window for its tree
switches that app into its accessibility mode, which costs it memory and CPU for as long as it
runs. The caption is a plain window property and switches nothing on.

## Sleep on this laptop (Modern Standby)

Modern Standby laptops (S0 low-power idle) may never send `PBT_APMSUSPEND` when the lid closes,
or send it late, while desktop apps are throttled or frozen. The display goes off first, every
time. So the watcher combines two sources: suspend/resume, and the console display state
(`crates/capture-windows/src/power.rs`):

- asleep = suspended **or** display off; one `Sleep` and one `Wake` per change of the combined
  state;
- a resume clears both (the "display on" that follows may be late);
- input seen after the display went off also ends it (a missed "display on" can't stop recording
  for good);
- dimmed counts as on.

A display that turns off by its own timeout while someone sits idle in front of it counts as
asleep too: nothing on screen, nothing to record, as with a lock.

**Live:** only injected (test 6 posts `PBT_APMSUSPEND` and `PBT_APMRESUMEAUTOMATIC` to the
daemon's own window). The real suspend and display callbacks are registered (the display one
fires at registration, and the daemon reported the display on), but the laptop was never put to
sleep. On the owner's checklist.

## Idle, calls and keep-awake tools

Windows tells any process whether *some* process holds `ES_DISPLAY_REQUIRED`
(`SystemExecutionState`), not which: listing the requests (`powercfg /requests`) needs admin
rights. On macOS the daemon can tell an app's assertion from a keep-awake tool's; on Windows it
can't. So a keep-awake tool that holds the display on (PowerToys Awake with "keep screen on", a
presentation mode, a remote-control agent) keeps the user "active" past the 5-minute timeout.

On this laptop something held `ES_DISPLAY_REQUIRED` for the whole session (it couldn't be named
without admin rights), and a vendor's OLED-care screen saver had the screen. The rule now: a
display request counts only while no screen saver has the screen. Behind a screen saver nobody
watches a call, so idle starts at the last input as designed.

## Per app

How each row is known:

- **live**: seen on this laptop by an end-to-end test (named), through the real watcher or the
  real readers;
- **unit**: the rule is tested in `crates/capture-windows/src/doc.rs` on the app's documented
  caption or object model, not seen live;
- **expected**: from the app's documented behaviour; not verified.

On the reference laptop (Windows 11 Home 26H2, build 26300; Microsoft 365 apps 16.0.20430):
14 October 2026 (I3, behind a screen saver) and 15 October 2026 (I3b, the screen awake: tests
1 to 5 live, all ten tests passing in one run).

| app | app id | installed | document path | edited | untitled | how known |
|---|---|---|---|---|---|---|
| Word | `winword.exe` | yes | COM `FullName` when `Path` isn't empty (a local path; an `https:` OneDrive or SharePoint URL is not kept) | COM `Saved` (the caption doesn't change) | COM `Path` empty (any language); without COM, "Document1" | **live**: through COM (2b), and through the focus, the hooks and the store (test 2); app switches (test 1); a saved path redacted (test 5) |
| Excel | `excel.exe` | yes | as Word (`ActiveWorkbook`) | COM `Saved` | COM `Path` empty; without COM, "Book1" | **live** through COM (2b) and the focus (test 2) |
| PowerPoint | `powerpnt.exe` | yes | as Word (`DocumentWindow.Presentation`) | COM `Saved` (an `MsoTriState`) | COM `Path` empty; without COM, "Presentation1" | **live** through COM (2b) and the focus (test 2) |
| Notepad (Windows 11) | `notepad.exe` | yes | none (the caption has the file name only) | a leading `*` in the caption | "Untitled" (English; the system's word is not read yet) | **unit**, and the watcher's path **live** through a stand-in (below; tests 1 and 2, typed into for real). Notepad itself was **never started**: it restores its previous session's tabs at launch, which on this laptop are the owner's (its `TabState` folder held 45 files on 15 Oct) |
| Notepad++ | `notepad++.exe` | no | none | leading `*` | "new 1" | unit |
| VS Code, Cursor, Windsurf, VSCodium | `code.exe`, `cursor.exe`, … | no | none (caption only; no UIA on Electron) | leading `●` (`${dirty}` in the default `window.title`) | "Untitled-1" | unit |
| Explorer | `explorer.exe` | yes | none | never | never | **live** (test 1). The caption is `<folder> - File Explorer` on Windows 11, not the folder's name alone |
| Edge, Chrome and the other browsers | `msedge.exe`, `chrome.exe`, … | Edge, Chrome | **never read** | — | — | **live** (test 4, Edge and Chrome, fresh profiles): the time lands under the browser as "page hidden"; the planted title and file name are in no byte of the store and not in the probe |
| password managers, the credential prompt | `keepassxc.exe`, `1password.exe`, `credentialuibroker.exe`, … | — | **never read** | — | — | **live** (test 3, the test app as `KeePassXC.exe`): no event names it, its caption is in no byte, its time is excluded; the real apps by name, unit |

### App switches, live

`e2e_1_app_switches_land_within_two_seconds`, 15 October 2026: the Notepad stand-in, an Explorer
window, Word and Edge brought forward in turn, twice. Each app event reached the probe within
0–11 ms of the window coming forward (the bound is 2 s), over three runs.

### Office, live

`e2e_2b_office_signals_without_focus`, 14 and 15 October 2026, Microsoft 365 apps 16.0.20430: each
state read the way the daemon reads it (the caption with `GetWindowTextW`, the document through
the real `OfficeReader` over COM, the Windows rules). On 14 October the app's window was behind a
screen saver (COM needs no focus). Three runs: 12 reads each time, no timeout, no failure.

`e2e_2_document_state`, 15 October 2026: the same states through the focus: the foreground hook
choosing Office's window, the title hook re-reading it, the daemon's Office reads, the store.
Every state below landed as shown, in Word, Excel and PowerPoint.

| app | new | typed | saved to a temp path | typed again |
|---|---|---|---|---|
| Word | no document, untitled | edited, untitled | that path, not edited | that path, edited |
| Excel | no document, untitled | edited, untitled | that path, not edited | that path, edited |
| PowerPoint | no document, untitled | edited, untitled | that path, not edited | that path, edited |

"Typed" is through the object model (Word's `Content.InsertAfter`, a cell's value, a new slide),
which sets `Saved` exactly as typing does.

Paths are stored redacted like any title: a digit run of 9 or more digits (separators allowed)
becomes `[number]`, anywhere in the path. So a folder named after a date and time or an id may
be stored as `[number]`; the e2e tests' own scratch folders (`<pid>-<ms>`) are.

### The Notepad stand-in

`crates/e2e/src/bin/test-window.rs`, copied as `notepad.exe` with `--editor Notepad`: a real
window with an edit control whose caption follows Notepad's (`Untitled - Notepad`, `*Untitled -
Notepad` once typed into). It proves the watcher's path for a caption-only app (the hook, the
read, the rules, the store), not Notepad's own captions. Live on 15 October (test 2): new →
untitled; typed (real keys) → edited, untitled; saved → neither; typed again → edited. Check
Notepad's own captions by hand on a PC whose Notepad has no session to restore: new, type,
save, type, close, with `kudu probe --all`.

## To fill the unverified rows

1. With the screen awake and nobody using the PC for 10 minutes, run `powershell
   -ExecutionPolicy Bypass -File scripts\e2e-windows.ps1` (`-IdleS 180` for 3 minutes, `-IdleS
   0` at your own desk). Tests 1 to 5 drive the UI: app switches, document state through the
   focus, the excluded app, the browsers, redaction. The tests' own keys don't count as
   someone using the PC (`ui::ledger`), so one run drives them all.
2. For other apps: open a saved and an unsaved document, run `kudu probe --all`, and note what
   the window events say (the document, `[edited]`, `[untitled]`), with the date and the app's
   version.
