//! The section 12 API and its implementation over a backend.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

use ami_types::{
    Aspect, Destination, GroupId, GroupReceipt, IdentityHash, LinkQuality, Priority, SendError,
    SendReceipt,
};
use bytes::Bytes;

use crate::{Backend, Inbound, Inboxes};

/// The contract applications such as Kizuna depend on (spec §12). The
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

    /// Sends `payload` to every member of `group`.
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
}

/// A node: the section 12 API over a backend.
#[derive(Debug)]
pub struct Ami<B> {
    backend: B,
    inboxes: Inboxes,
    closed: AtomicBool,
}

impl<B: Backend> Ami<B> {
    /// A node over `backend`, which delivers into `inboxes`.
    pub const fn new(backend: B, inboxes: Inboxes) -> Self {
        Self {
            backend,
            inboxes,
            closed: AtomicBool::new(false),
        }
    }

    /// The backend, for the code that drives it. Applications are handed
    /// the node as `impl Network`, not this.
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// Shuts the node down: sends are refused, and streams yield what they
    /// hold, then end.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.inboxes.close();
    }

    fn checked_send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> Result<SendReceipt, SendError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(SendError::Closed);
        }
        let max = self.backend.max_payload(to);
        if payload.len() > max {
            return Err(SendError::PayloadTooLarge { max });
        }
        self.backend.send(to, class, payload)
    }
}

impl<B: Backend> Network for Ami<B> {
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

    async fn send_group(
        &self,
        _group: &GroupId,
        _class: Priority,
        _payload: Bytes,
    ) -> Result<GroupReceipt, SendError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(SendError::Closed);
        }
        // Group delivery arrives in Phase 3 (decision register D6).
        Err(SendError::Unsupported)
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
}

impl<B> Drop for Ami<B> {
    /// Dropping the node closes it, so no `recv` waits for ever.
    fn drop(&mut self) {
        self.inboxes.close();
    }
}
