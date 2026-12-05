//! Plain types shared by every Kouneli crate: identity hashes, destinations,
//! application names, priority classes, limits, and the public API's errors,
//! receipts and link quality reports (spec §3, §5, §11, §12).
//!
//! This crate depends on nothing (spec §3). Anything that hashes, encrypts or
//! carries payload bytes lives in a higher crate: hashing in `kouneli-crypto` and
//! `kouneli-wire`, and `Inbound` with its messages in `kouneli-core` (decision register
//! D5).

mod aspect;
mod error;
mod group;
mod hash;
mod interface;
pub mod limits;
mod options;
mod priority;
mod quality;
mod receipt;
mod urgency;

pub use aspect::{ASPECT_MAX_LEN, Aspect, AspectError};
pub use error::{AnnounceDataError, GroupError, SendError};
pub use group::{GroupDelivery, GroupReceipt};
pub use hash::{Destination, GroupId, IdentityHash, TRUNCATED_HASH_LEN};
pub use interface::InterfaceId;
pub use options::SendOptions;
pub use priority::Priority;
pub use quality::{ALL_LOST_PPM, LinkQuality};
pub use receipt::{Delivery, ReceiptResolver, SendReceipt};
pub use urgency::Urgency;
