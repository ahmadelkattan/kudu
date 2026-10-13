//! macOS capture: the frontmost app, its focused window and document (through Accessibility,
//! observers first, a slow poll behind them), idle, lock, sleep and clock jumps, as
//! [`solo_capture::Signal`]s.
//!
//! The design is in [`core`], pure and tested on any OS: what is read when, what is never read
//! (browser and excluded-app windows), and what is sent while locked or asleep. The macOS layer
//! ([`macos`], macOS only) turns notifications, Accessibility callbacks and a 1 s timer with
//! tolerance into calls on it, all on the main thread's run loop.
//!
//! It is gentle with other apps: it reads only shallow attributes of the focused window
//! (`AXFocusedWindow`, `AXTitle`, `AXDocument`, the close button's `AXEdited`), never walks a
//! web-content tree, and never sets `AXEnhancedUserInterface` or `AXManualAccessibility`, which
//! switch Chrome and Electron apps into a heavier accessibility mode.

pub mod afk;
pub mod assertions;
pub mod clock;
pub mod core;
pub mod doc;
#[cfg(target_os = "macos")]
pub mod macos;
