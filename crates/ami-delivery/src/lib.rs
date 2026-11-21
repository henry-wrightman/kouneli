//! What becomes of a sent message (spec §10, §12, decision register D47,
//! D61): single packets awaiting delivery proofs, messages awaiting a link's
//! acknowledgement, and the recently seen packets that keep duplicates out;
//! the messages a node holds for a recipient come next (ADR 0012). State
//! machines with no I/O and no engine: `ami-node` wires them in. Each is
//! bounded (spec §2).

mod link_receipts;
mod receipts;
mod seen;

pub use link_receipts::LinkReceipts;
pub use receipts::{PROOF_WAIT, QUEUE_WAIT_MAX, RECEIPTS_MAX, Receipts};
pub use seen::SeenPackets;
