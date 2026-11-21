//! What a group send returns (spec §12, ADR 0011): each member's own
//! result, so one member's failure is read on its own.

use crate::{Delivery, Destination, SendError, SendReceipt};

/// Each member a group send tried, with its result: a receipt, or the reason
/// that member's send failed. The node's own destinations aren't listed.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct GroupReceipt {
    members: Vec<(Destination, Result<SendReceipt, SendError>)>,
}

impl GroupReceipt {
    /// A receipt from each member's result, in the order they were tried.
    /// For `Network` implementations other than Ami's own.
    #[must_use]
    pub const fn new(members: Vec<(Destination, Result<SendReceipt, SendError>)>) -> Self {
        Self { members }
    }

    /// Each member tried, in order, with its result.
    pub fn members(&self) -> &[(Destination, Result<SendReceipt, SendError>)] {
        &self.members
    }

    /// The result for `to`, if it was tried.
    #[must_use]
    pub fn member(&self, to: &Destination) -> Option<&Result<SendReceipt, SendError>> {
        self.members
            .iter()
            .find_map(|(member, result)| (member == to).then_some(result))
    }

    /// How the members stand now. Never waits.
    #[must_use]
    pub fn delivery(&self) -> GroupDelivery {
        self.members
            .iter()
            .fold(GroupDelivery::default(), |counts, (_, result)| {
                counts.with(result.as_ref().ok().map(SendReceipt::delivery))
            })
    }

    /// Waits until no member's receipt is pending, then says how they stand.
    /// With no members it returns at once. Works on any async runtime, or
    /// none.
    pub async fn delivered(&self) -> GroupDelivery {
        let mut counts = GroupDelivery::default();
        for (_, result) in &self.members {
            let settled = match result {
                Ok(receipt) => Some(receipt.delivered().await),
                Err(_) => None,
            };
            counts = counts.with(settled);
        }
        counts
    }
}

/// How a group send's members stand: counts that add up to the members
/// tried.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct GroupDelivery {
    /// Receipts that are [`Delivery::Delivered`].
    pub delivered: usize,
    /// Receipts that are [`Delivery::Unconfirmed`].
    pub unconfirmed: usize,
    /// Receipts still [`Delivery::Pending`].
    pub pending: usize,
    /// Members whose send returned an error.
    pub not_sent: usize,
}

impl GroupDelivery {
    /// Counts given in the order of the fields.
    #[must_use]
    pub const fn new(
        delivered: usize,
        unconfirmed: usize,
        pending: usize,
        not_sent: usize,
    ) -> Self {
        Self {
            delivered,
            unconfirmed,
            pending,
            not_sent,
        }
    }

    /// These counts, with one more member: its delivery, or `None` if its
    /// send failed.
    const fn with(self, member: Option<Delivery>) -> Self {
        let mut counts = self;
        match member {
            Some(Delivery::Delivered) => counts.delivered = counts.delivered.saturating_add(1),
            Some(Delivery::Unconfirmed) => {
                counts.unconfirmed = counts.unconfirmed.saturating_add(1)
            }
            Some(Delivery::Pending) => counts.pending = counts.pending.saturating_add(1),
            None => counts.not_sent = counts.not_sent.saturating_add(1),
        }
        counts
    }
}
