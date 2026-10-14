//! The always-on part: the binary's `daemon` command. One recorder thread owns the encrypted store;
//! the OS watcher (on macOS, on the main thread's run loop) and the local socket feed it
//! messages. While the daemon runs, only it opens the store, and the CLI talks to it through
//! the socket.

pub mod host;
pub mod lock;
// The dev install before the rename only ever existed on macOS.
#[cfg(unix)]
pub mod migrate;
pub mod paths;
pub mod proto;
pub mod service;
pub mod zone;

#[cfg(unix)]
pub mod client;
#[cfg(target_os = "macos")]
pub mod launchd;
#[cfg(unix)]
pub mod run;
#[cfg(unix)]
pub mod server;
