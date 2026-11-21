//! Spec §12's group send as UniFFI types (ADR 0011): a receipt with each
//! member's own result, as a list, since iterators and borrowed results
//! don't cross the bindings.

use std::sync::Arc;

use ami_core::{GroupDelivery, GroupReceipt};

use crate::network::AmiReceipt;
use crate::types::AmiSendError;

/// One member a group send tried: its receipt, or why its send failed.
#[derive(uniffi::Record)]
pub struct AmiGroupMember {
    /// The member's destination: 16 bytes.
    pub destination: Vec<u8>,
    /// The member's receipt, if its send went out.
    pub receipt: Option<Arc<AmiReceipt>>,
    /// Why its send failed, if it did.
    pub error: Option<AmiSendError>,
}

/// How a group send's members stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AmiGroupDelivery {
    pub delivered: u64,
    pub unconfirmed: u64,
    pub pending: u64,
    pub not_sent: u64,
}

impl From<GroupDelivery> for AmiGroupDelivery {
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
pub struct AmiGroupReceipt(pub(crate) GroupReceipt);

#[uniffi::export]
impl AmiGroupReceipt {
    /// Each member tried, in order, with its receipt or error.
    pub fn members(&self) -> Vec<AmiGroupMember> {
        self.0
            .members()
            .iter()
            .map(|(to, result)| AmiGroupMember {
                destination: to.as_bytes().to_vec(),
                receipt: result
                    .as_ref()
                    .ok()
                    .map(|receipt| Arc::new(AmiReceipt(receipt.clone()))),
                error: result.as_ref().err().cloned().map(AmiSendError::from),
            })
            .collect()
    }

    /// How the members stand now; never waits.
    pub fn delivery(&self) -> AmiGroupDelivery {
        self.0.delivery().into()
    }

    /// Waits until no member is pending.
    pub async fn delivered(&self) -> AmiGroupDelivery {
        self.0.delivered().await.into()
    }
}
