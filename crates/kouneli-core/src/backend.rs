//! The internal backend trait (spec §4, decision register D29). No backend
//! type appears in the public API: [`crate::Kouneli`] wraps one.

use bytes::Bytes;
use kouneli_types::{
    AnnounceDataError, Aspect, Destination, GroupId, IdentityHash, LinkQuality, Priority,
    SendError, SendOptions, SendReceipt, Urgency,
};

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

    /// Queues `payload`, already checked against [`Backend::max_payload`],
    /// with `options`, whose hold isn't zero: held for up to
    /// [`SendOptions::held_for`], sent again when `to` appears, until
    /// delivered or the hold ends (spec §12, ADR 0012). Taking the options
    /// lets later ones, such as custody, arrive without a new signature. A
    /// backend that can't hold says so.
    ///
    /// # Errors
    ///
    /// The section 12 reasons it can't be held, or
    /// [`SendError::Unsupported`] if this backend doesn't hold.
    fn send_held(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        options: &SendOptions,
    ) -> Result<SendReceipt, SendError> {
        let _ = (to, class, payload, options);
        Err(SendError::Unsupported)
    }

    /// Queues `payload`, already checked against
    /// [`kouneli_types::limits::TRANSFER_PAYLOAD_MAX`], as a chunked
    /// transfer to `to` in `class` (spec §12, D137). A backend without
    /// transfers says so.
    ///
    /// # Errors
    ///
    /// The section 12 reasons it can't be sent, or
    /// [`SendError::Unsupported`] if this backend doesn't offer transfers.
    fn send_transfer(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        urgency: Urgency,
    ) -> Result<SendReceipt, SendError> {
        let _ = (to, class, payload, urgency);
        Err(SendError::Unsupported)
    }

    /// The node is closing: messages held for later sends end, their
    /// receipts unconfirmed (spec §12). Nothing to do for a backend that
    /// doesn't hold.
    fn close(&self) {}

    /// Sends `payload` in `class` to `group`'s `members`, the node's own left
    /// out, in the order given, and returns each member's result, as a
    /// group send's receipt lists them. `None` leaves the send to `kouneli-core`,
    /// one copy per member (§12): a backend without group delivery, or with
    /// no member it could reach by one transmission (ADR 0016).
    fn send_group(
        &self,
        group: &GroupId,
        members: &[Destination],
        class: Priority,
        payload: &Bytes,
    ) -> Option<Vec<(Destination, Result<SendReceipt, SendError>)>> {
        let _ = (group, members, class, payload);
        None
    }

    /// The application defined `group`, whose distinct `members` are given.
    /// Group delivery's stage 2 takes keys only for groups the node's own
    /// application defined (ADR 0016). Nothing to do for a backend without
    /// it.
    fn group_defined(&self, group: &GroupId, members: &[Destination]) {
        let _ = (group, members);
    }

    /// The application forgot `group`, and any keys for it go too.
    fn group_forgotten(&self, group: &GroupId) {
        let _ = group;
    }

    /// Sets the data the node's destination for `aspect` announces, before
    /// or after it is registered; empty clears it (spec §12, ADR 0018).
    ///
    /// # Errors
    ///
    /// The section 12 reasons it is refused, or
    /// [`AnnounceDataError::Unsupported`] if this backend doesn't carry it.
    fn set_announce_data(&self, aspect: &Aspect, data: Bytes) -> Result<(), AnnounceDataError> {
        let _ = (aspect, data);
        Err(AnnounceDataError::Unsupported)
    }

    /// Whether this backend hands verified announces for `aspect` to
    /// [`crate::Inboxes::hear_announce`] (spec §12, ADR 0018).
    ///
    /// # Errors
    ///
    /// [`AnnounceDataError::ReservedAspect`] for an aspect the backend keeps
    /// for itself, or [`AnnounceDataError::Unsupported`] if it hands none.
    fn hears_announces(&self, aspect: &Aspect) -> Result<(), AnnounceDataError> {
        let _ = aspect;
        Err(AnnounceDataError::Unsupported)
    }

    /// Recent round-trip time and loss to `peer`, if a link is open (D14).
    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality>;
}
