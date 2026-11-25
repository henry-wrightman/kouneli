//! What becomes of a sent message (spec §10, §12, decision register D47,
//! D61): single packets awaiting delivery proofs, messages awaiting a link's
//! acknowledgement, the recently seen packets that keep duplicates out, and
//! the messages a node holds for a recipient (ADR 0012). State
//! machines with no I/O and no engine: `kouneli-node` wires them in. Each is
//! bounded (spec §2).

mod holds;
mod link_receipts;
mod receipts;
mod seen;

pub use holds::{
    ATTEMPT_SPACING_MAX, ATTEMPTS_MAX, HELD_MAX, HELD_PAYLOAD_MAX, HELD_PER_DESTINATION_MAX,
    HeldId, Holds, PATH_ASK_INTERVAL, RELEASED_MAX,
};
pub use link_receipts::LinkReceipts;
pub use receipts::{PROOF_WAIT, QUEUE_WAIT_MAX, RECEIPTS_MAX, Receipts};
pub use seen::SeenPackets;
