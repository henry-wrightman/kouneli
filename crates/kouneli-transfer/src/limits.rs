//! How much reassembly may hold (decision register D8, D26). A node may lower
//! each limit but never raise it.

use kouneli_types::limits::{
    TRANSFER_BYTES_MAX, TRANSFER_PEER_BYTES_MAX, TRANSFER_TOTAL_BYTES_MAX, TRANSFERS_PER_PEER_MAX,
    TRANSFERS_TOTAL_MAX,
};

/// Limits on transfers in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferLimits {
    per_peer: usize,
    total: usize,
    bytes_each: usize,
    bytes_per_peer: usize,
    bytes_total: usize,
}

impl TransferLimits {
    /// The D8 limits: 4 transfers per peer and 128 in all; each at most 8 MiB,
    /// 8 MiB per peer and 32 MiB in all.
    pub const MAX: Self = Self {
        per_peer: TRANSFERS_PER_PEER_MAX,
        total: TRANSFERS_TOTAL_MAX,
        bytes_each: TRANSFER_BYTES_MAX,
        bytes_per_peer: TRANSFER_PEER_BYTES_MAX,
        bytes_total: TRANSFER_TOTAL_BYTES_MAX,
    };

    /// Limits no higher than [`TransferLimits::MAX`]: each value above its
    /// maximum is lowered to it.
    #[must_use]
    pub fn new(
        per_peer: usize,
        total: usize,
        bytes_each: usize,
        bytes_per_peer: usize,
        bytes_total: usize,
    ) -> Self {
        Self {
            per_peer: per_peer.min(TRANSFERS_PER_PEER_MAX),
            total: total.min(TRANSFERS_TOTAL_MAX),
            bytes_each: bytes_each.min(TRANSFER_BYTES_MAX),
            bytes_per_peer: bytes_per_peer.min(TRANSFER_PEER_BYTES_MAX),
            bytes_total: bytes_total.min(TRANSFER_TOTAL_BYTES_MAX),
        }
    }

    /// Transfers in progress from one peer.
    #[must_use]
    pub const fn per_peer(&self) -> usize {
        self.per_peer
    }

    /// Transfers in progress in all.
    #[must_use]
    pub const fn total(&self) -> usize {
        self.total
    }

    /// Bytes in one transfer.
    #[must_use]
    pub const fn bytes_each(&self) -> usize {
        self.bytes_each
    }

    /// Bytes reserved by one peer's transfers in progress.
    #[must_use]
    pub const fn bytes_per_peer(&self) -> usize {
        self.bytes_per_peer
    }

    /// Bytes reserved by every transfer in progress.
    #[must_use]
    pub const fn bytes_total(&self) -> usize {
        self.bytes_total
    }
}
