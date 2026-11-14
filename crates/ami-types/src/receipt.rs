//! What a successful send returns (spec §12).
//!
//! A receipt says Ami accepted the payload for sending. Signed proof that the
//! recipient got it (spec §10) comes with links in `ami-link`.

/// A single-destination send was accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SendReceipt {}

impl SendReceipt {
    /// A receipt for an accepted send.
    #[must_use]
    pub const fn accepted() -> Self {
        Self {}
    }
}

/// A group send was accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GroupReceipt {
    /// Members the payload was handed to, not counting the sender.
    pub members: usize,
}

impl GroupReceipt {
    /// A receipt for a group send handed to `members` members.
    #[must_use]
    pub const fn accepted(members: usize) -> Self {
        Self { members }
    }
}
