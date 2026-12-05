//! Chunked transfer (spec §10, decision register D8, D26): payloads larger
//! than one message, split into frames that fit a link message and
//! reassembled with an integrity check.
//!
//! Every message on an Kouneli link is a [`Frame`]: an application message, or a
//! transfer's start, chunk, abort, refusal or receipt (D137). The link already delivers its
//! messages reliably, in order and authenticated (D24), so this crate only
//! frames, splits, reassembles and limits.
//!
//! Reassembly buffers are the likeliest target for exhausting memory (D8),
//! so a transfer states its size before any data arrives, and one that would
//! pass a limit is refused before anything is allocated. Like the link table,
//! nothing here does I/O or reads a clock.

mod error;
mod frame;
mod limits;
mod outgoing;
mod reassembly;

pub use error::{Refused, TransferError};
pub use frame::{CHUNK_LEN, Frame, MESSAGE_MDU, START_LEN, message};
pub use limits::TransferLimits;
pub use outgoing::Outgoing;
pub use reassembly::{Delivered, MIN_RATE_BYTES_PER_S, Reassembly, STALL_US};
