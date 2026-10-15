//! The core: the event model, heartbeat merge, privacy rules, the encrypted store and the
//! metric queries. It captures nothing itself; watchers feed it [`kudu_capture::Signal`]s.
//!
//! The contract is written down in `docs/EVENTS.md` and `docs/METRICS.md`.

pub mod contexts;
pub mod error;
pub mod heartbeat;
pub mod key;
pub mod metrics;
pub mod model;
pub mod privacy;
pub mod recorder;
pub mod segments;
pub mod store;
pub mod time;
pub mod tools;

pub use error::{Error, Result};
pub use kudu_capture as capture;
pub use kudu_capture::Ms;
