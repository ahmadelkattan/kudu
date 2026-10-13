//! solo's core: the event model, heartbeat merge, privacy rules, the encrypted store and the
//! metric queries. It captures nothing itself; watchers feed it [`solo_capture::Signal`]s.
//!
//! The contract is written down in `docs/EVENTS.md` and `docs/METRICS.md`.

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

pub use error::{Error, Result};
pub use solo_capture as capture;
pub use solo_capture::Ms;
