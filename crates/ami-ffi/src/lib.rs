//! UniFFI bindings for Kotlin, and later Swift, over `ami-runner` (spec §3,
//! §14, ADR 0006). WASM comes in Phase 3, apart from these.
//!
//! [`AmiNode`] starts and runs a node on a thread of its own; [`AmiNetwork`]
//! is spec §12's API, with [`AmiReceipt`], [`AmiGroupReceipt`] and
//! [`AmiInbound`].
//! [`AmiBluetoothLink`] carries one Bluetooth LE connection's chunks between
//! Kotlin's GATT code and the node (ADR 0007). Hashes cross as
//! 16-byte arrays. Keys stay in the data directory and never cross. There
//! are no callbacks into Kotlin: it pulls with `recv` and `delivered`.
//! `cargo xtask bindgen` writes the Kotlin from the built library.

mod bluetooth;
mod group;
mod network;
mod node;
mod types;

pub use bluetooth::AmiBluetoothLink;
pub use group::{AmiGroupDelivery, AmiGroupMember, AmiGroupReceipt};
pub use network::{AmiInbound, AmiNetwork, AmiReceipt};
pub use node::{AmiNode, AmiNodeStatus, AmiOptions};
pub use types::{AmiDelivery, AmiError, AmiLinkQuality, AmiMessage, AmiPriority, AmiSendError};

uniffi::setup_scaffolding!();
