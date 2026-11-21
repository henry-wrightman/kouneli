//! The internal backend trait (spec §4, decision register D29). No backend
//! type appears in the public API: [`crate::Ami`] wraps one.

use ami_types::{Aspect, Destination, IdentityHash, LinkQuality, Priority, SendError, SendReceipt};
use bytes::Bytes;

/// What a node needs from the protocol underneath. A backend hands what it
/// receives to the node's [`crate::Inboxes`].
pub trait Backend: Send + Sync {
    /// The node's identity.
    fn local_identity(&self) -> IdentityHash;

    /// The node's destination for `aspect`, which it starts accepting and
    /// announcing.
    fn register(&self, aspect: &Aspect) -> Destination;

    /// Whether `to` is one of the node's own destinations, which a group send
    /// leaves out (spec §12).
    fn is_local(&self, to: &Destination) -> bool;

    /// The largest payload `to` accepts, after the class byte (D29).
    fn max_payload(&self, to: &Destination) -> usize;

    /// Queues `payload`, already checked against [`Backend::max_payload`],
    /// in `class`'s outbound queue.
    ///
    /// # Errors
    ///
    /// The section 12 reasons it can't be sent.
    fn send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> Result<SendReceipt, SendError>;

    /// Recent round-trip time and loss to `peer`, if a link is open (D14).
    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality>;
}
