//! The Reticulum-compatible backend (spec §4, decision register D29, D30, D31): a
//! node engine with no I/O that wires routing, single packets and identity
//! behind `ami-core`'s backend trait, with links to neighbours (D31). `amid`
//! and `ami-sim` drive it. Transfers and forwarding for other nodes follow.

mod backend;
mod budget;
mod engine;
mod links;
mod outbound;
mod seen;

pub use ami_crypto::Zeroizing;
pub use ami_route::{Millis, RouterConfig};
pub use ami_wire::{IdentityKeys, SECRET_KEY_LEN};
pub use backend::NodeBackend;
pub use budget::INBOUND_PACKETS_PER_SECOND;
pub use engine::{ANNOUNCE_INTERVAL, Engine, NodeError, SINGLE_PAYLOAD_MAX};
