//! Runs an Kouneli node on Tokio over real interfaces (spec §14, decision
//! register D11, D33, D41).
//!
//! [`Node`] drives the `kouneli-node` engine on the caller's Tokio runtime over
//! `kouneli-iface` interfaces, and hands out the section 12 API. [`NodeThread`]
//! runs one on a thread of its own, for callers with no Tokio runtime, such
//! as the Android bindings (ADR 0006). Applications
//! such as Ithrane link it in-process (D11); the `kounelid` daemon runs the same
//! node and adds its command line and control socket.
//!
//! The keys file ([`keys`]) and the emission-time file ([`emission`]) are
//! Unix-only for now (D10), like the daemon.

mod clock;
mod connect;
mod drive;
pub mod emission;
mod handle;
pub mod keys;
mod kiss;
mod node;
mod options;
mod radio;
mod thread;
mod watch;

pub use handle::NetworkHandle;
pub use kiss::{KissOpenError, KissPort};
pub use node::{Backend, Node};
pub use options::NodeOptions;
pub use thread::NodeThread;
pub use watch::NodeWatch;
