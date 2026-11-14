//! Announces, path tables and bandwidth budgets (spec §8).
//!
//! `ami-route` reads no clock and does no I/O: callers pass the current time
//! and the receiving interface, so the simulator and the real backend drive
//! the same code (decision register D1). It takes announces only as
//! [`ami_wire::VerifiedAnnounce`], so nothing unverified can create or change
//! routing state (invariant ROUTE-1). Every table has a configured limit at or
//! below the hard caps in `ami_types::limits` (invariant RES-1).

mod config;
mod identities;
mod paths;
mod router;
mod seen;
mod time;

pub use config::{ConfigError, DEFAULT_PATH_EXPIRY, MAX_PATH_EXPIRY, RouterConfig};
pub use paths::Path;
pub use router::{AnnounceOutcome, Router};
pub use time::Millis;
