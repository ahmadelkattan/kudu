# Session I3: Windows capture and the daemon

14 October 2026, on the reference Windows laptop (Windows 11 Home 26H2, build 26300, Intel Core
Ultra 9 285H, 16 logical CPUs, 31 GB, Microsoft 365 apps), unattended, steered through Remote
Control. It belongs to someone else: everything below ran in `C:\dev\kudu`, its `target\`, and
temp folders the session made and removed.

**Headline.** Kudu now records on Windows with the macOS design, not a copy of it. The watcher's
state machine, idle, clock and document rules moved out of `capture-macos` into a shared crate
(`crates/watcher`), and `crates/capture-windows` drives it. It follows the foreground app through
out-of-context window-event hooks (no DLL in any process, no input hook), reads captions with
`GetWindowTextW` and Office's document through Office's own object model, and never touches a
browser's or a password manager's window. The daemon is the same daemon: one store, a 5 s
flush, the same JSON lines over a named pipe whose ACL holds only the user and SYSTEM, the key in
Credential Manager under the brand's target, and a per-user login item whose supervisor brought
the daemon back 1.4–1.5 s after `taskkill /F`. TODO budget headline.

**What got in the way.** A vendor's OLED-care screen saver held the laptop's screen for the whole
session. While a screen saver has the input desktop, Windows lets no program bring a window
forward or type (`SetForegroundWindow` fails, `SendInput` is refused), and the session must not
dismiss it (it is the owner's app, and waking the screen is a person's job). So every test that
drives the UI (1 to 5) skipped with that reason, and the budget hour had no app switching.
Everything that doesn't need the focus ran live: lock and sleep injected, `taskkill /F` under the
supervisor, the real login item, the pipe, Office's document signals through COM behind the
screen saver, the budget, and the other-apps check. The finding that came out of it is a product
fix (decision 4): something on this laptop held "display required" all session, which by the
brief's rule would have kept the user "active" forever.

TODO
