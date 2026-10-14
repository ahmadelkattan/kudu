//! The watcher's design, shared by the macOS and Windows watchers. Everything here is pure and
//! tested on any OS with a fake OS:
//!
//! - [`core`]: the state machine. OS events in, [`kudu_capture::Signal`]s out; what is read
//!   when, what is never read (browser and excluded-app windows), what is sent while locked or
//!   asleep. Every question to the OS goes through [`core::Os`].
//! - [`afk`]: idle after a timeout, back-dated to the last input, with bridging.
//! - [`clock`]: wall-clock jumps against a monotonic clock that counts through sleep.
//! - [`doc`]: from a window's shallow attributes to an observation (path, edited, untitled), with
//!   the macOS rules; each OS can give its own ([`core::Config::describe_window`]).
//!
//! The OS layers (`kudu-capture-macos`, `kudu-capture-windows`) only turn OS notifications and
//! a 1 s timer into calls on [`core::WatcherCore`].

pub mod afk;
pub mod clock;
pub mod core;
pub mod doc;
