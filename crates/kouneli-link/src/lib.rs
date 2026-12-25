//! Encrypted sessions and delivery (spec §9, §10).
//!
//! So far: encrypted single packets to a destination's identity, signed
//! delivery proofs, links opened by the three-packet handshake, and numbered,
//! acknowledged messages on links, and the table that keeps links alive and
//! times them out. Chunked transfer is in `kouneli-transfer` (D26).
//!
//! Sizes follow ADR 0004: the 383-byte limit and the handshake's packet sizes
//! are stated there. The layouts are *observe*, Kouneli's working assumption until
//! the interop rig confirms them: the ephemeral key first, the token's key
//! split and HKDF output, the key derivation inputs, the proof layouts, the
//! link ID, the context values and the message envelope (decision register
//! D22, D23, D24, D25).
//!
//! The handshake does no I/O and reads no clock: callers pass the time in
//! microseconds and send the packets returned.

mod channel;
mod control;
mod envelope;
mod error;
mod handshake;
mod packet;
mod proof;
mod proof_packet;
mod session;
mod shape;
mod single;
mod table;

pub use channel::{
    CHANNEL_WINDOW, CHANNEL_WINDOW_MAX, CHECKS_PER_TRANSMISSION, CONTEXT_CHANNEL, GAP_MAX_US,
    MAX_TRIES,
};
pub use control::{CONTEXT_KEEPALIVE, CONTEXT_LINK_CLOSE};
pub use envelope::{ENVELOPE_LEN, Envelope, INITIATOR_MESSAGE_TYPE, RESPONDER_MESSAGE_TYPE};
pub use error::LinkError;
pub use handshake::{
    LINK_PROOF_LEN, LINK_REQUEST_LEN, PendingLink, SIGNALLING_LEN, proves_link, respond,
};
pub use packet::{CONTEXT_LINK_PROOF, CONTEXT_LINK_RTT, LinkId, LinkPacket};
pub use proof::{DeliveryProof, PROOF_LEN};
pub use proof_packet::ProofPacket;
pub use session::{Link, Received};
pub use single::{EncryptedPayload, SINGLE_OVERHEAD_MIN, open_single, seal_single};
pub use table::{
    Classifier, CloseReason, EARLY_AHEAD_MAX, HANDSHAKE_TIMEOUT_US, KEEPALIVE_US, LinkEvent,
    LinkTable, Output, STALE_US,
};
