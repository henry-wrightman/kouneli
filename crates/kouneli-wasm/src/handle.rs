//! What an application holds (D33): the section 12 API and nothing else, so
//! it can't take the engine's lock and hold it across an await.

use std::future::Future;
use std::sync::Arc;

use bytes::Bytes;
use kouneli_core::{
    AnnounceDataError, Announces, Aspect, Destination, GroupError, GroupId, GroupReceipt,
    IdentityHash, Inbound, Kouneli, LinkQuality, Network, Priority, SendError, SendOptions,
    SendReceipt, Urgency,
};
use kouneli_node::{Millis, NodeBackend};

/// The backend a browser node runs: the engine with the page's clock.
pub(crate) type Backend = NodeBackend<fn() -> Millis>;

/// The section 12 API of a running browser node. Cheap to clone.
#[derive(Clone, Debug)]
pub struct BrowserNetwork(pub(crate) Arc<Kouneli<Backend>>);

impl Network for BrowserNetwork {
    fn local_identity(&self) -> IdentityHash {
        self.0.local_identity()
    }

    fn max_payload(&self, to: &Destination) -> usize {
        self.0.max_payload(to)
    }

    fn send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send {
        self.0.send(to, class, payload)
    }

    fn send_with(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        options: &SendOptions,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send {
        self.0.send_with(to, class, payload, options)
    }

    fn send_transfer(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        urgency: Urgency,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send {
        self.0.send_transfer(to, class, payload, urgency)
    }

    fn define_group(&self, members: &[Destination]) -> Result<GroupId, GroupError> {
        self.0.define_group(members)
    }

    fn forget_group(&self, group: &GroupId) {
        self.0.forget_group(group);
    }

    fn send_group(
        &self,
        group: &GroupId,
        class: Priority,
        payload: Bytes,
    ) -> impl Future<Output = Result<GroupReceipt, SendError>> + Send {
        self.0.send_group(group, class, payload)
    }

    fn subscribe(&self, aspect: &Aspect) -> Inbound {
        self.0.subscribe(aspect)
    }

    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality> {
        self.0.link_quality(peer)
    }

    fn set_announce_data(&self, aspect: &Aspect, data: Bytes) -> Result<(), AnnounceDataError> {
        self.0.set_announce_data(aspect, data)
    }

    fn announces(&self, aspect: &Aspect) -> Result<Announces, AnnounceDataError> {
        self.0.announces(aspect)
    }
}
