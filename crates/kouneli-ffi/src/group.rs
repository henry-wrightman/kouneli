//! Spec §12's group send as UniFFI types (ADR 0011): a receipt with each
//! member's own result, as a list, since iterators and borrowed results
//! don't cross the bindings.

use std::sync::Arc;

use kouneli_core::{GroupDelivery, GroupReceipt};

use crate::network::KouneliReceipt;
use crate::types::KouneliSendError;

/// One member a group send tried: its receipt, or why its send failed.
#[derive(uniffi::Record)]
pub struct KouneliGroupMember {
    /// The member's destination: 16 bytes.
    pub destination: Vec<u8>,
    /// The member's receipt, if its send went out.
    pub receipt: Option<Arc<KouneliReceipt>>,
    /// Why its send failed, if it did.
    pub error: Option<KouneliSendError>,
}

/// How a group send's members stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KouneliGroupDelivery {
    pub delivered: u64,
    pub unconfirmed: u64,
    pub pending: u64,
    pub not_sent: u64,
}

impl From<GroupDelivery> for KouneliGroupDelivery {
    fn from(counts: GroupDelivery) -> Self {
        let wide = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        Self {
            delivered: wide(counts.delivered),
            unconfirmed: wide(counts.unconfirmed),
            pending: wide(counts.pending),
            not_sent: wide(counts.not_sent),
        }
    }
}

/// What became of a group send: each member tried, the node's own
/// destinations left out.
#[derive(uniffi::Object)]
pub struct KouneliGroupReceipt(pub(crate) GroupReceipt);

#[uniffi::export]
impl KouneliGroupReceipt {
    /// Each member tried, in order, with its receipt or error.
    pub fn members(&self) -> Vec<KouneliGroupMember> {
        self.0
            .members()
            .iter()
            .map(|(to, result)| KouneliGroupMember {
                destination: to.as_bytes().to_vec(),
                receipt: result
                    .as_ref()
                    .ok()
                    .map(|receipt| Arc::new(KouneliReceipt(receipt.clone()))),
                error: result.as_ref().err().cloned().map(KouneliSendError::from),
            })
            .collect()
    }

    /// How the members stand now; never waits.
    pub fn delivery(&self) -> KouneliGroupDelivery {
        self.0.delivery().into()
    }

    /// Waits until no member is pending.
    pub async fn delivered(&self) -> KouneliGroupDelivery {
        self.0.delivered().await.into()
    }
}
