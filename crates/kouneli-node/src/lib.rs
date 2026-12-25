//! The Reticulum-compatible backend (spec §4, decision register D29, D30, D31,
//! D39): a node engine with no I/O that wires routing, single packets and
//! identity behind `kouneli-core`'s backend trait, with links to neighbours (D31)
//! and, on a transport node, single packets forwarded for others (D39). `kounelid`
//! and `kouneli-sim` drive it. Transfers and forwarding links follow.

mod backend;
mod budget;
mod class_shares;
mod emission;
mod engine;
mod links;
mod outbound;
mod path_requests;
mod path_waits;
mod relay_links;
mod transfers;

pub use backend::NodeBackend;
pub use budget::{
    INBOUND_PACKETS_PER_SECOND, INBOUND_PACKETS_PER_SECOND_FAST, INBOUND_PACKETS_PER_SECOND_NODE,
};
pub use emission::EMISSION_RESERVE;
pub use engine::{
    ANNOUNCE_INTERVAL, EMISSION_RETRY, Engine, FORWARDED_MAX, LOW_BANDWIDTH_BPS, NodeError,
    OPEN_ANNOUNCE_BURST, ROOM_RETRY, SINGLE_PAYLOAD_MAX, SLOT_PROOFS_MAX,
};
pub use kouneli_crypto::Zeroizing;
pub use kouneli_delivery::{PROOF_WAIT, QUEUE_WAIT_MAX, RECEIPTS_MAX};
pub use kouneli_mode::{AirTiming, AirTimingError, Capabilities, GROUP_PROOF_LEN};
pub use kouneli_route::{Millis, RouterConfig};
/// The most interfaces routing tracks (D8).
pub use kouneli_types::limits::INTERFACES_MAX;
pub use kouneli_wire::{EMISSION_TIME_MAX, IdentityKeys, SECRET_KEY_LEN};
pub use links::LINK_IDLE_US;
pub use path_requests::{PATH_ANSWER_INTERVAL, PATH_REQUEST_INTERVAL};
pub use path_waits::{
    PATH_REQUESTS_PASSED_ON_IN_ALL_PER_MINUTE, PATH_REQUESTS_PASSED_ON_PER_MINUTE,
};
pub use relay_links::{RELAY_LINKS_MAX, RELAY_LINKS_PER_INTERFACE};
