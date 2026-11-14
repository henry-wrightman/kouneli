//! Encrypted sessions, delivery and chunked transfer (spec §9, §10).
//!
//! So far: encrypted single packets to a destination's identity, and signed
//! delivery proofs. Links and chunked transfer follow.
//!
//! Layouts here follow ADR 0004 where it states them (the 383-byte limit, the
//! token format). The key derivation inputs and the proof layout are
//! *observe*: Ami's working assumption until the interop rig confirms them.

mod error;
mod proof;
mod single;

pub use error::LinkError;
pub use proof::{DeliveryProof, PROOF_LEN};
pub use single::{EncryptedPayload, SINGLE_OVERHEAD_MIN, open_single, seal_single};
