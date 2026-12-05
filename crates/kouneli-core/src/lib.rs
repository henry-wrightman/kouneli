//! Kouneli's public API, inbound streams and the internal backend trait (spec
//! §4, §12, decision register D5, D29).
//!
//! [`Kouneli`] implements [`Network`] over a [`Backend`]: `kouneli-node` for the
//! Reticulum-compatible protocol, or the simulator. No backend or runtime
//! type appears in the API (ADR 0003).

mod announces;
mod backend;
mod config;
mod groups;
mod inbound;
mod network;

pub use announces::{Announces, HeardAnnounce};
pub use backend::Backend;
pub use config::InboundConfig;
pub use groups::group_id;
pub use inbound::{Inbound, InboundMessage, Inboxes};
pub use kouneli_types::{
    AnnounceDataError, Aspect, Delivery, Destination, GroupDelivery, GroupError, GroupId,
    GroupReceipt, IdentityHash, LinkQuality, Priority, ReceiptResolver, SendError, SendOptions,
    SendReceipt, Urgency,
};
pub use network::{Kouneli, Network};
