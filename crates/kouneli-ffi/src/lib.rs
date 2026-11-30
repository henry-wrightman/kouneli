//! UniFFI bindings for Kotlin, and later Swift, over `kouneli-runner` (spec §3,
//! §14, ADR 0006). WASM comes in Phase 3, apart from these.
//!
//! [`KouneliNode`] starts and runs a node on a thread of its own; [`KouneliNetwork`]
//! is spec §12's API, with [`KouneliReceipt`], [`KouneliGroupReceipt`] and
//! [`KouneliInbound`], and [`KouneliAnnounces`] for the announces heard.
//! [`KouneliBluetoothLink`] carries one Bluetooth LE connection's chunks between
//! Kotlin's GATT code and the node (ADR 0007). Hashes cross as
//! 16-byte arrays. Keys stay in the data directory and never cross. There
//! are no callbacks into Kotlin: it pulls with `recv` and `delivered`.
//! `cargo xtask bindgen` writes the Kotlin from the built library.

mod announces;
mod bluetooth;
mod group;
mod network;
mod node;
mod types;

pub use announces::{KouneliAnnounceDataError, KouneliAnnounces, KouneliHeardAnnounce};
pub use bluetooth::KouneliBluetoothLink;
pub use group::{KouneliGroupDelivery, KouneliGroupMember, KouneliGroupReceipt};
pub use network::{KouneliInbound, KouneliNetwork, KouneliReceipt};
pub use node::{KouneliNode, KouneliNodeStatus, KouneliOptions};
pub use types::{
    KouneliDelivery, KouneliError, KouneliLinkQuality, KouneliMessage, KouneliPriority,
    KouneliSendError,
};

uniffi::setup_scaffolding!();
