//! Spec §12's API as UniFFI objects (ADR 0006): `AmiNetwork`, `AmiReceipt`
//! and `AmiInbound`. The async methods need no runtime (ADR 0003 rule 5),
//! so Kotlin's coroutines poll them.

use std::sync::Arc;

use std::time::Duration;

use ami_core::{Inbound, Network, SendOptions, SendReceipt};
use ami_runner::NetworkHandle;
use bytes::Bytes;

use crate::group::AmiGroupReceipt;
use crate::types::{
    self, AmiDelivery, AmiError, AmiLinkQuality, AmiMessage, AmiPriority, AmiSendError,
};

/// A running node's section 12 API.
#[derive(uniffi::Object)]
pub struct AmiNetwork(pub(crate) NetworkHandle);

#[uniffi::export]
impl AmiNetwork {
    /// This node's identity hash: 16 bytes.
    pub fn local_identity(&self) -> Vec<u8> {
        self.0.local_identity().as_bytes().to_vec()
    }

    /// The largest payload `to` accepts, in bytes.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] if `to` isn't 16 bytes.
    pub fn max_payload(&self, to: Vec<u8>) -> Result<u64, AmiError> {
        let to = types::destination(&to)
            .ok_or_else(|| AmiError::invalid("a destination is 16 bytes"))?;
        Ok(u64::try_from(self.0.max_payload(&to)).unwrap_or(u64::MAX))
    }

    /// Sends `payload` to `to` in class `priority`. Spec §12 calls it
    /// `class`, which Kotlin reserves.
    ///
    /// # Errors
    ///
    /// An [`AmiSendError`] as spec §12 gives, or
    /// [`AmiSendError::InvalidDestination`] if `to` isn't 16 bytes.
    pub async fn send(
        &self,
        to: Vec<u8>,
        priority: AmiPriority,
        payload: Vec<u8>,
    ) -> Result<Arc<AmiReceipt>, AmiSendError> {
        let to = types::destination(&to).ok_or(AmiSendError::InvalidDestination)?;
        let receipt = self
            .0
            .send(&to, priority.into(), Bytes::from(payload))
            .await?;
        Ok(Arc::new(AmiReceipt(receipt)))
    }

    /// Sends `payload` to `to` in class `priority`, held for up to
    /// `hold_ms` milliseconds (at most seven days) and sent again when `to`
    /// appears, until delivered or the hold ends (spec §12, ADR 0012). A
    /// hold of zero is [`AmiNetwork::send`].
    ///
    /// # Errors
    ///
    /// As [`AmiNetwork::send`], plus [`AmiSendError::HoldFull`].
    pub async fn send_with(
        &self,
        to: Vec<u8>,
        priority: AmiPriority,
        payload: Vec<u8>,
        hold_ms: u64,
    ) -> Result<Arc<AmiReceipt>, AmiSendError> {
        let to = types::destination(&to).ok_or(AmiSendError::InvalidDestination)?;
        let options = SendOptions::new().hold(Duration::from_millis(hold_ms));
        let sending = self
            .0
            .send_with(&to, priority.into(), Bytes::from(payload), &options);
        Ok(Arc::new(AmiReceipt(sending.await?)))
    }

    /// Holds the group with `members`, 16 bytes each, and returns its id,
    /// the same on every node (spec §12).
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] for a member that isn't 16 bytes or no
    /// members; [`AmiError::TooManyMembers`] and
    /// [`AmiError::TooManyGroups`] with the bound; [`AmiError::Closed`].
    pub fn define_group(&self, members: Vec<Vec<u8>>) -> Result<Vec<u8>, AmiError> {
        let members = members
            .iter()
            .map(|member| types::destination(member))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| AmiError::invalid("a member is 16 bytes"))?;
        Ok(self.0.define_group(&members)?.as_bytes().to_vec())
    }

    /// Stops holding `group`, for every caller; an unknown id does nothing.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] if `group` isn't 16 bytes.
    pub fn forget_group(&self, group: Vec<u8>) -> Result<(), AmiError> {
        let group = types::group(&group).ok_or_else(|| AmiError::invalid("a group is 16 bytes"))?;
        self.0.forget_group(&group);
        Ok(())
    }

    /// Sends to every member of `group` but the node's own destinations,
    /// and returns each member's result.
    ///
    /// # Errors
    ///
    /// [`AmiSendError::UnknownGroup`], `Closed` or `PayloadTooLarge` for the
    /// send as a whole, or [`AmiSendError::InvalidDestination`] if `group`
    /// isn't 16 bytes.
    pub async fn send_group(
        &self,
        group: Vec<u8>,
        priority: AmiPriority,
        payload: Vec<u8>,
    ) -> Result<Arc<AmiGroupReceipt>, AmiSendError> {
        let group = types::group(&group).ok_or(AmiSendError::InvalidDestination)?;
        let sending = self
            .0
            .send_group(&group, priority.into(), Bytes::from(payload));
        Ok(Arc::new(AmiGroupReceipt(sending.await?)))
    }

    /// A bounded stream of what arrives for `aspect`.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] if `aspect` isn't a valid name.
    pub fn subscribe(&self, aspect: &str) -> Result<Arc<AmiInbound>, AmiError> {
        let aspect = types::aspect(aspect)?;
        Ok(Arc::new(AmiInbound(self.0.subscribe(&aspect))))
    }

    /// `peer`'s link quality, if a link to it is open.
    ///
    /// # Errors
    ///
    /// [`AmiError::InvalidInput`] if `peer` isn't 16 bytes.
    pub fn link_quality(&self, peer: Vec<u8>) -> Result<Option<AmiLinkQuality>, AmiError> {
        let peer = types::identity(&peer)?;
        Ok(self.0.link_quality(&peer).map(AmiLinkQuality::from))
    }
}

/// What became of one sent message.
#[derive(uniffi::Object)]
pub struct AmiReceipt(pub(crate) SendReceipt);

#[uniffi::export]
impl AmiReceipt {
    /// The delivery now; never waits.
    pub fn delivery(&self) -> AmiDelivery {
        self.0.delivery().into()
    }

    /// Waits until the delivery is no longer pending.
    pub async fn delivered(&self) -> AmiDelivery {
        self.0.delivered().await.into()
    }
}

/// A bounded stream of messages for one aspect.
#[derive(uniffi::Object)]
pub struct AmiInbound(Inbound);

#[uniffi::export]
impl AmiInbound {
    /// The next message, if one is queued; never waits.
    pub fn try_recv(&self) -> Option<AmiMessage> {
        self.0.try_recv().map(AmiMessage::from)
    }

    /// Waits for the next message; `None` once the node has stopped and
    /// the stream is empty.
    pub async fn recv(&self) -> Option<AmiMessage> {
        self.0.recv().await.map(AmiMessage::from)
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
