//! Helpers for the planted end-to-end tests in `tests/`: a daemon in a scratch store, app
//! activation, checks that never prompt, and scans of the store's bytes. Every test is
//! `#[ignore]`; `scripts/e2e-macos.sh` and `scripts/e2e-windows.ps1` run them on real machines.

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;

#[cfg(any(target_os = "macos", windows))]
pub use imp::*;

/// The browser extension's tests (I4): Chrome for Testing, a local web server, DevTools.
#[cfg(target_os = "macos")]
pub mod browser;
