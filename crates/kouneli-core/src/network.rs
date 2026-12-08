//! The section 12 API and its implementation over a backend.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

use bytes::Bytes;
use kouneli_types::limits::TRANSFER_PAYLOAD_MAX;
use kouneli_types::{
    AnnounceDataError, Aspect, Destination, GroupError, GroupId, GroupReceipt, IdentityHash,
    LinkQuality, Priority, SendError, SendOptions, SendReceipt, Urgency,
};

use crate::groups::{Groups, rotated};
use crate::{Announces, Backend, Inbound, Inboxes};

/// The contract applications such as Ithrane depend on (spec §12). The
/// futures `send` and `send_group` return are `Send` and need no particular
/// runtime.
pub trait Network: Send + Sync {
    /// This node's identity.
    fn local_identity(&self) -> IdentityHash;

    /// The largest payload `to` accepts.
    fn max_payload(&self, to: &Destination) -> usize;

    /// Sends `payload` to `to` in `class`.
    fn send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send;

    /// Sends `payload` to `to` in `class` with `options`: with a hold, the
    /// node keeps it and sends it again when `to` appears, until delivered
    /// or the hold ends (spec §12, ADR 0012). With none, it is
    /// [`Network::send`].
    fn send_with(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        options: &SendOptions,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send;

    /// Sends `payload`, up to 8 MiB less one byte, to `to` in `class` as a
    /// chunked transfer over a link; the destination's stream receives it
    /// whole (spec §12, D137). Low-bandwidth interfaces carry it only if it
    /// is [`Urgency::Necessary`] (spec §13). An implementation that doesn't
    /// offer transfers needn't write this: it returns
    /// [`SendError::Unsupported`].
    fn send_transfer(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        urgency: Urgency,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send {
        let _ = (to, class, payload, urgency);
        std::future::ready(Err(SendError::Unsupported))
    }

    /// Holds the group with `members` and returns its id, the same on every
    /// node (spec §12, ADR 0011). A group already held is returned as it is.
    ///
    /// # Errors
    ///
    /// A [`GroupError`] for no members, too many, too many groups held, or a
    /// closed node.
    fn define_group(&self, members: &[Destination]) -> Result<GroupId, GroupError>;

    /// Stops holding `group`, for every caller on the node. An unknown id
    /// does nothing, and receipts already returned stay valid.
    fn forget_group(&self, group: &GroupId);

    /// Sends `payload` to every member of `group` but the node's own
    /// destinations, one copy each, and returns each member's result.
    fn send_group(
        &self,
        group: &GroupId,
        class: Priority,
        payload: Bytes,
    ) -> impl Future<Output = Result<GroupReceipt, SendError>> + Send;

    /// The bounded stream of messages to `aspect`.
    fn subscribe(&self, aspect: &Aspect) -> Inbound;

    /// Recent round-trip time and loss to `peer`, if a link is open.
    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality>;

    /// Sets the data the node's destination for `aspect` announces, at most
    /// 256 bytes, before or after subscribing; empty clears it (spec §12,
    /// ADR 0018). It goes out with the destination's next announce.
    ///
    /// # Errors
    ///
    /// An [`AnnounceDataError`] for data too large or opening like Kouneli
    /// mode's field, `ami.node`, too many aspects, or a closed node.
    fn set_announce_data(&self, aspect: &Aspect, data: Bytes) -> Result<(), AnnounceDataError>;

    /// The bounded stream of announces for `aspect` from other nodes, each
    /// later than the last delivered for its destination, whatever routing
    /// did with it (spec §12, ADR 0018). It registers no destination.
    ///
    /// # Errors
    ///
    /// An [`AnnounceDataError`] for `ami.node`, too many streams, or a
    /// closed node.
    fn announces(&self, aspect: &Aspect) -> Result<Announces, AnnounceDataError>;
}

/// A node: the section 12 API over a backend.
#[derive(Debug)]
pub struct Kouneli<B> {
    backend: B,
    inboxes: Inboxes,
    groups: Groups,
    closed: AtomicBool,
}

impl<B: Backend> Kouneli<B> {
    /// A node over `backend`, which delivers into `inboxes`.
    pub const fn new(backend: B, inboxes: Inboxes) -> Self {
        Self {
            backend,
            inboxes,
            groups: Groups::new(),
            closed: AtomicBool::new(false),
        }
    }

    /// The backend, for the code that drives it. Applications are handed
    /// the node as `impl Network`, not this.
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// Shuts the node down: sends are refused, messages held for later
    /// sends end unconfirmed, and streams yield what they hold, then end.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.backend.close();
        self.inboxes.close();
    }

    fn checked_send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> Result<SendReceipt, SendError> {
        self.check(to, &payload)?;
        self.backend.send(to, class, payload)
    }

    /// Refuses a send from a closed node, or one larger than `to` takes.
    fn check(&self, to: &Destination, payload: &Bytes) -> Result<(), SendError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(SendError::Closed);
        }
        let max = self.backend.max_payload(to);
        if payload.len() > max {
            return Err(SendError::PayloadTooLarge { max });
        }
        Ok(())
    }

    /// A group send, which fails as a whole only when the node is closed,
    /// the group isn't held, or the payload is above the smallest limit
    /// among the members it sends to (spec §12).
    fn checked_group_send(
        &self,
        group: &GroupId,
        class: Priority,
        payload: &Bytes,
    ) -> Result<GroupReceipt, SendError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(SendError::Closed);
        }
        let held = self.groups.members(group).ok_or(SendError::UnknownGroup)?;
        let members: Vec<Destination> = held
            .into_iter()
            .filter(|member| !self.backend.is_local(member))
            .collect();
        let smallest = members.iter().map(|m| self.backend.max_payload(m)).min();
        if let Some(max) = smallest.filter(|max| payload.len() > *max) {
            return Err(SendError::PayloadTooLarge { max });
        }
        // Counted only once the send goes out, among the members it sends to.
        let turn = self.groups.next_turn(group);
        let order = rotated(&members, turn);
        if let Some(results) = self.backend.send_group(group, &order, class, payload) {
            return Ok(GroupReceipt::new(results));
        }
        let results = order
            .into_iter()
            .map(|to| {
                let result = self.checked_send(&to, class, payload.clone());
                (to, result)
            })
            .collect();
        Ok(GroupReceipt::new(results))
    }
}

impl<B: Backend> Network for Kouneli<B> {
    fn local_identity(&self) -> IdentityHash {
        self.backend.local_identity()
    }

    fn max_payload(&self, to: &Destination) -> usize {
        self.backend.max_payload(to)
    }

    async fn send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> Result<SendReceipt, SendError> {
        self.checked_send(to, class, payload)
    }

    async fn send_with(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        options: &SendOptions,
    ) -> Result<SendReceipt, SendError> {
        if options.held_for().is_zero() {
            return self.checked_send(to, class, payload);
        }
        self.check(to, &payload)?;
        self.backend.send_held(to, class, payload, options)
    }

    async fn send_transfer(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        urgency: Urgency,
    ) -> Result<SendReceipt, SendError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(SendError::Closed);
        }
        if payload.len() > TRANSFER_PAYLOAD_MAX {
            return Err(SendError::PayloadTooLarge {
                max: TRANSFER_PAYLOAD_MAX,
            });
        }
        self.backend.send_transfer(to, class, payload, urgency)
    }

    fn define_group(&self, members: &[Destination]) -> Result<GroupId, GroupError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(GroupError::Closed);
        }
        let group = self.groups.define(members)?;
        // The backend gets the list as held: distinct and sorted.
        if let Some(held) = self.groups.members(&group) {
            self.backend.group_defined(&group, &held);
            // Forgotten meanwhile on another thread: so it is there too.
            if self.groups.members(&group).is_none() {
                self.backend.group_forgotten(&group);
            }
        }
        Ok(group)
    }

    fn forget_group(&self, group: &GroupId) {
        self.groups.forget(group);
        self.backend.group_forgotten(group);
    }

    async fn send_group(
        &self,
        group: &GroupId,
        class: Priority,
        payload: Bytes,
    ) -> Result<GroupReceipt, SendError> {
        self.checked_group_send(group, class, &payload)
    }

    /// After the node has closed, the aspect isn't registered with the
    /// backend, and the stream returned yields nothing.
    fn subscribe(&self, aspect: &Aspect) -> Inbound {
        let destination = if self.closed.load(Ordering::Acquire) {
            Destination::from_bytes([0; 16])
        } else {
            self.backend.register(aspect)
        };
        self.inboxes.stream(destination, aspect)
    }

    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality> {
        self.backend.link_quality(peer)
    }

    fn set_announce_data(&self, aspect: &Aspect, data: Bytes) -> Result<(), AnnounceDataError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(AnnounceDataError::Closed);
        }
        self.backend.set_announce_data(aspect, data)
    }

    fn announces(&self, aspect: &Aspect) -> Result<Announces, AnnounceDataError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(AnnounceDataError::Closed);
        }
        self.backend.hears_announces(aspect)?;
        self.inboxes.announces(aspect)
    }
}

impl<B> Drop for Kouneli<B> {
    /// Dropping the node closes it, so no `recv` waits for ever.
    fn drop(&mut self) {
        self.inboxes.close();
    }
}
