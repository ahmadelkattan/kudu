//! Windows capture: the foreground app, its window's caption, Office's document through COM,
//! idle, lock, sleep and clock jumps, as [`kudu_capture::Signal`]s.
//!
//! The design is the shared one (`kudu-watcher`, the same state machine as macOS, tested with
//! a fake OS). What is Windows-specific and pure is here and tested on any OS:
//! [`doc`] (the document, edited and untitled rules per app) and [`power`] (suspend and the
//! display combined into one asleep state). The Win32 layer ([`win`], Windows only) turns
//! window-event hooks, session and power notifications and a 1 s timer into calls on the
//! shared core, on one thread with a message-only window.
//!
//! It is gentle with other apps: no DLL in any process (out-of-context event hooks), no
//! keyboard or mouse hook, no UI Automation or MSAA on any window (titles come from
//! `GetWindowTextW`), and never a browser's or an excluded app's caption.

pub mod doc;
pub mod power;
#[cfg(windows)]
pub mod win;
