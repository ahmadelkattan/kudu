//! Contexts and activity types (I5), outside the daemon: the suggester, the model sidecar's
//! client and its batch job, the label session and the eval. The deterministic classification
//! itself (rules, tables, cached answers, neighbours) is `kudu_core::contexts`, which the daemon
//! runs too. The spec is `docs/CONTEXTS.md`.

pub mod eval;
pub mod job;
pub mod label;
pub mod model;
pub mod persona;
pub mod power;
pub mod suggest;
