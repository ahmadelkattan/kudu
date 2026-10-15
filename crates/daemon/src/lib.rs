//! The always-on part: the binary's `daemon` command. One recorder thread owns the encrypted store;
//! the OS watcher (on macOS, on the main thread's run loop; on Windows, on its own thread) and
//! the local socket (a named pipe on Windows) feed it messages. While the daemon runs, only it
//! opens the store, and the CLI talks to it through the socket or pipe.

pub mod browsers;
pub mod contexts;
pub mod host;
pub mod lock;
pub mod native_host;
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

// Windows: the same modules' API over a named pipe, and the login item in HKCU's Run key.
#[cfg(windows)]
#[path = "client_windows.rs"]
pub mod client;
#[cfg(windows)]
#[path = "run_windows.rs"]
pub mod run;
#[cfg(windows)]
#[path = "server_windows.rs"]
pub mod server;
#[cfg(windows)]
pub mod win;
#[cfg(windows)]
pub mod winlogin;
