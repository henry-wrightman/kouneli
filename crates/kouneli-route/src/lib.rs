//! Announces, path tables and bandwidth budgets (spec §8).
//!
//! `kouneli-route` reads no clock and does no I/O: callers pass the current time
//! and the receiving interface, so the simulator and the real backend drive
//! the same code (decision register D1). It takes announces only as
//! [`kouneli_wire::VerifiedAnnounce`], so nothing unverified can create or change
//! routing state (invariant ROUTE-1). Every table has a configured limit at or
//! below the hard caps in `kouneli_types::limits` (invariant RES-1).

mod admission;
mod answers;
mod bucket;
mod config;
mod lru;
mod outbound;
mod paths;
mod reverse;
mod router;
mod seen;
mod time;

pub use admission::AdmissionConfig;
pub use bucket::Rate;
pub use config::{
    ConfigError, DEFAULT_PATH_EXPIRY, DEFAULT_RELAY_MAX_AGE, MAX_PATH_EXPIRY, MAX_RELAY_MAX_AGE,
    RouterConfig,
};
pub use outbound::Medium;
pub use paths::Path;
pub use reverse::{REVERSE_PER_INTERFACE, REVERSE_TABLE_MAX, REVERSE_WAIT, Reverse, ReverseTable};
pub use router::{AnnounceOutcome, Router};
pub use time::Millis;
