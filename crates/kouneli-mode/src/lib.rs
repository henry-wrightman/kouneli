//! Kouneli mode (spec §11, ADR 0013): messages between Kouneli nodes carried in
//! ordinary packets, and the capabilities a node offers in its announces.
//! Its first capability is group delivery's stage 2 (ADR 0016, D87): the
//! keys each sender gives the members of a group, and their acceptance.
//!
//! State machines with no I/O and no engine, as in `kouneli-delivery`:
//! `kouneli-node` wires them in. Everything is bounded (spec §2).

mod air;
mod capabilities;
mod group;
mod header;
mod keys;
mod peers;

use core::time::Duration;

pub use air::{
    AirTiming, AirTimingError, BACKOFF_MAX, GROUP_PROOF_LEN, NO_LIMIT_PROOF_BUDGET, SLOT_GUARD,
};
pub use capabilities::{
    Capabilities, FIELD_LEN, VERSION, after_field, field, opens_with_field, read_field,
};
pub use group::{
    CONTENTS_HEADER_LEN, ContentsError, GROUP_MESSAGE_MAX, GROUP_PROOF_PAYLOAD_LEN, GroupContents,
    PROOFS_MAX, ProofBudget, ProofWait, ReplayWindow, WINDOW, deadline, expected_map, member_index,
    prove, rank, slot,
};
pub use header::{
    HEADER_LEN, Header, HeaderError, KEY_ACCEPTED, KEY_MESSAGE, MESSAGE_VERSION, MessageKind,
};
pub use keys::{
    Acceptance, Exchange, FIRST_SPREAD_MS, GROUPS_MAX, GroupKey, HELD_MAX, KEY_ID_LEN, KeyAccepted,
    KeyMessage, KeysError, MEMBERS_MAX, MemberKeys, MessageError, Outgoing, RESEND_JITTER_MS,
    RESEND_MS, RESENDS_MAX, ROTATION_MS, ROTATION_SECS, ROTATION_SPREAD_MS, Refusal, SenderKeys,
    Taken, ToPeer,
};
pub use peers::{PEERS_MAX, Peers};

/// The name, with its aspect, of the per-node destination Kouneli-mode messages
/// go to: `ami`, aspect `node`, under the node's identity (ADR 0013).
pub const NODE_ASPECT: &str = "ami.node";

/// How often a node offering Kouneli mode announces `ami.node`: often enough for
/// transport nodes to keep its path, rarely enough to cost little airtime.
pub const NODE_ANNOUNCE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
