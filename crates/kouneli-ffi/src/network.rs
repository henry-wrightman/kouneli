//! Spec §12's API as UniFFI objects (ADR 0006): `KouneliNetwork`, `KouneliReceipt`
//! and `KouneliInbound`. The async methods need no runtime (ADR 0003 rule 5),
//! so Kotlin's coroutines poll them.

use std::sync::Arc;

use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Inbound, Network, SendOptions, SendReceipt};
use kouneli_runner::NetworkHandle;

use crate::announces::{KouneliAnnounceDataError, KouneliAnnounces};
use crate::group::KouneliGroupReceipt;
use crate::types::{
    self, KouneliDelivery, KouneliError, KouneliLinkQuality, KouneliMessage, KouneliPriority,
    KouneliSendError,
};

/// A running node's section 12 API.
#[derive(uniffi::Object)]
pub struct KouneliNetwork(pub(crate) NetworkHandle);

#[uniffi::export]
impl KouneliNetwork {
    /// This node's identity hash: 16 bytes.
    pub fn local_identity(&self) -> Vec<u8> {
        self.0.local_identity().as_bytes().to_vec()
    }

    /// The largest payload `to` accepts, in bytes.
    ///
    /// # Errors
    ///
    /// [`KouneliError::InvalidInput`] if `to` isn't 16 bytes.
    pub fn max_payload(&self, to: Vec<u8>) -> Result<u64, KouneliError> {
        let to = types::destination(&to)
            .ok_or_else(|| KouneliError::invalid("a destination is 16 bytes"))?;
        Ok(u64::try_from(self.0.max_payload(&to)).unwrap_or(u64::MAX))
    }

    /// Sends `payload` to `to` in class `priority`. Spec §12 calls it
    /// `class`, which Kotlin reserves.
    ///
    /// # Errors
    ///
    /// An [`KouneliSendError`] as spec §12 gives, or
    /// [`KouneliSendError::InvalidDestination`] if `to` isn't 16 bytes.
    pub async fn send(
        &self,
        to: Vec<u8>,
        priority: KouneliPriority,
        payload: Vec<u8>,
    ) -> Result<Arc<KouneliReceipt>, KouneliSendError> {
        let to = types::destination(&to).ok_or(KouneliSendError::InvalidDestination)?;
        let receipt = self
            .0
            .send(&to, priority.into(), Bytes::from(payload))
            .await?;
        Ok(Arc::new(KouneliReceipt(receipt)))
    }

    /// Sends `payload` to `to` in class `priority`, held for up to
    /// `hold_ms` milliseconds (at most seven days) and sent again when `to`
    /// appears, until delivered or the hold ends (spec §12, ADR 0012). A
    /// hold of zero is [`KouneliNetwork::send`].
    ///
    /// # Errors
    ///
    /// As [`KouneliNetwork::send`], plus [`KouneliSendError::HoldFull`].
    pub async fn send_with(
        &self,
        to: Vec<u8>,
        priority: KouneliPriority,
        payload: Vec<u8>,
        hold_ms: u64,
    ) -> Result<Arc<KouneliReceipt>, KouneliSendError> {
        let to = types::destination(&to).ok_or(KouneliSendError::InvalidDestination)?;
        let options = SendOptions::new().hold(Duration::from_millis(hold_ms));
        let sending = self
            .0
            .send_with(&to, priority.into(), Bytes::from(payload), &options);
        Ok(Arc::new(KouneliReceipt(sending.await?)))
    }

    /// Holds the group with `members`, 16 bytes each, and returns its id,
    /// the same on every node (spec §12).
    ///
    /// # Errors
    ///
    /// [`KouneliError::InvalidInput`] for a member that isn't 16 bytes or no
    /// members; [`KouneliError::TooManyMembers`] and
    /// [`KouneliError::TooManyGroups`] with the bound; [`KouneliError::Closed`].
    pub fn define_group(&self, members: Vec<Vec<u8>>) -> Result<Vec<u8>, KouneliError> {
        let members = members
            .iter()
            .map(|member| types::destination(member))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| KouneliError::invalid("a member is 16 bytes"))?;
        Ok(self.0.define_group(&members)?.as_bytes().to_vec())
    }

    /// Stops holding `group`, for every caller; an unknown id does nothing.
    ///
    /// # Errors
    ///
    /// [`KouneliError::InvalidInput`] if `group` isn't 16 bytes.
    pub fn forget_group(&self, group: Vec<u8>) -> Result<(), KouneliError> {
        let group =
            types::group(&group).ok_or_else(|| KouneliError::invalid("a group is 16 bytes"))?;
        self.0.forget_group(&group);
        Ok(())
    }

    /// Sends to every member of `group` but the node's own destinations,
    /// and returns each member's result.
    ///
    /// # Errors
    ///
    /// [`KouneliSendError::UnknownGroup`], `Closed` or `PayloadTooLarge` for the
    /// send as a whole, or [`KouneliSendError::InvalidDestination`] if `group`
    /// isn't 16 bytes.
    pub async fn send_group(
        &self,
        group: Vec<u8>,
        priority: KouneliPriority,
        payload: Vec<u8>,
    ) -> Result<Arc<KouneliGroupReceipt>, KouneliSendError> {
        let group = types::group(&group).ok_or(KouneliSendError::InvalidDestination)?;
        let sending = self
            .0
            .send_group(&group, priority.into(), Bytes::from(payload));
        Ok(Arc::new(KouneliGroupReceipt(sending.await?)))
    }

    /// A bounded stream of what arrives for `aspect`.
    ///
    /// # Errors
    ///
    /// [`KouneliError::InvalidInput`] if `aspect` isn't a valid name.
    pub fn subscribe(&self, aspect: &str) -> Result<Arc<KouneliInbound>, KouneliError> {
        let aspect = types::aspect(aspect)?;
        Ok(Arc::new(KouneliInbound(self.0.subscribe(&aspect))))
    }

    /// Sets the bytes this node's announces of `aspect` carry for other
    /// applications, at most 256; empty clears them. A change to a
    /// destination already announced goes out at once, within the node's
    /// pace (spec §12, ADR 0018).
    ///
    /// # Errors
    ///
    /// A [`KouneliAnnounceDataError`] as spec §12 gives, or
    /// [`KouneliAnnounceDataError::InvalidAspect`].
    pub fn set_announce_data(
        &self,
        aspect: &str,
        data: Vec<u8>,
    ) -> Result<(), KouneliAnnounceDataError> {
        let aspect = Aspect::new(aspect).map_err(|_| KouneliAnnounceDataError::InvalidAspect)?;
        Ok(self.0.set_announce_data(&aspect, Bytes::from(data))?)
    }

    /// A bounded stream of the announces other nodes make of `aspect`,
    /// each later than the last taken for its destination. It registers
    /// no destination.
    ///
    /// # Errors
    ///
    /// As [`KouneliNetwork::set_announce_data`].
    pub fn announces(
        &self,
        aspect: &str,
    ) -> Result<Arc<KouneliAnnounces>, KouneliAnnounceDataError> {
        let aspect = Aspect::new(aspect).map_err(|_| KouneliAnnounceDataError::InvalidAspect)?;
        Ok(Arc::new(KouneliAnnounces(self.0.announces(&aspect)?)))
    }

    /// `peer`'s link quality, if a link to it is open.
    ///
    /// # Errors
    ///
    /// [`KouneliError::InvalidInput`] if `peer` isn't 16 bytes.
    pub fn link_quality(&self, peer: Vec<u8>) -> Result<Option<KouneliLinkQuality>, KouneliError> {
        let peer = types::identity(&peer)?;
        Ok(self.0.link_quality(&peer).map(KouneliLinkQuality::from))
    }
}

/// What became of one sent message.
#[derive(uniffi::Object)]
pub struct KouneliReceipt(pub(crate) SendReceipt);

#[uniffi::export]
impl KouneliReceipt {
    /// The delivery now; never waits.
    pub fn delivery(&self) -> KouneliDelivery {
        self.0.delivery().into()
    }

    /// Waits until the delivery is no longer pending.
    pub async fn delivered(&self) -> KouneliDelivery {
        self.0.delivered().await.into()
    }
}

/// A bounded stream of messages for one aspect.
#[derive(uniffi::Object)]
pub struct KouneliInbound(Inbound);

#[uniffi::export]
impl KouneliInbound {
    /// The next message, if one is queued; never waits.
    pub fn try_recv(&self) -> Option<KouneliMessage> {
        self.0.try_recv().map(KouneliMessage::from)
    }

    /// Waits for the next message; `None` once the node has stopped and
    /// the stream is empty.
    pub async fn recv(&self) -> Option<KouneliMessage> {
        self.0.recv().await.map(KouneliMessage::from)
    }

    /// How many messages are queued.
    pub fn queued(&self) -> u64 {
        u64::try_from(self.0.len()).unwrap_or(u64::MAX)
    }

    /// How many messages the stream has dropped because it was full.
    pub fn dropped(&self) -> u64 {
        self.0.dropped()
    }
}
