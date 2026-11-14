//! Encrypted sessions, delivery and chunked transfer (spec §9, §10).
//!
//! So far: encrypted single packets to a destination's identity, and signed
//! delivery proofs. Links and chunked transfer follow.
//!
//! Sizes follow ADR 0004: the 383-byte limit is stated there. The layouts are
//! *observe*, Ami's working assumption until the interop rig confirms them:
//! the ephemeral key first, the token's key split and HKDF output, the key
//! derivation inputs and the proof layout (decision register D22).

mod error;
mod proof;
mod single;

pub use error::LinkError;
pub use proof::{DeliveryProof, PROOF_LEN};
pub use single::{EncryptedPayload, SINGLE_OVERHEAD_MIN, open_single, seal_single};
