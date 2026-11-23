//! Group delivery's stage 2 packets and proofs (ADR 0016 decisions 3 and 5,
//! D87): what a group packet's token carries, a member's replay window,
//! ranks, reply slots and the deadline, the proof and the sender's wait for
//! proofs, and a member's airtime budget for proofs. Nothing here does I/O.

mod budget;
mod contents;
mod proof;
mod slots;
mod window;

pub use budget::ProofBudget;
pub(crate) use contents::unseal;
pub use contents::{CONTENTS_HEADER_LEN, ContentsError, GROUP_MESSAGE_MAX, GroupContents};
pub use proof::{GROUP_PROOF_PAYLOAD_LEN, PROOFS_MAX, ProofWait, prove};
pub use slots::{deadline, expected_map, member_index, rank, slot};
pub use window::{ReplayWindow, WINDOW};
