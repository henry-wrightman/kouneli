//! One transfer in progress: its bytes so far, grown without passing the
//! stated size, and its deadlines.

use kouneli_crypto::SHA256_LEN;

use crate::{CHUNK_LEN, TransferError};

use super::{MIN_RATE_BYTES_PER_S, STALL_US};

#[derive(Debug)]
pub(super) struct Partial {
    pub(super) total: usize,
    pub(super) hash: [u8; SHA256_LEN],
    pub(super) bytes: Vec<u8>,
    last_us: u64,
    finish_by_us: u64,
}

impl Partial {
    pub(super) fn new(total: usize, hash: [u8; SHA256_LEN], now_us: u64) -> Self {
        Self {
            total,
            hash,
            bytes: Vec::new(),
            last_us: now_us,
            finish_by_us: now_us.saturating_add(time_allowed(total)),
        }
    }

    /// Appends a chunk. The buffer grows by doubling, as a `Vec` would, but
    /// never past the stated size, so memory never exceeds what was reserved.
    pub(super) fn append(&mut self, data: &[u8], now_us: u64) -> Result<(), TransferError> {
        let len = self.bytes.len();
        let room = self.total.saturating_sub(len);
        if data.len() > room {
            return Err(TransferError::Overrun);
        }
        // Room for this chunk and as much again as the buffer holds, capped
        // at the stated size. Nothing is allocated when the room is there.
        let grow = len.max(CHUNK_LEN).max(data.len()).min(room);
        self.bytes
            .try_reserve_exact(grow)
            .map_err(|_| TransferError::NoRoom)?;
        self.bytes.extend_from_slice(data);
        self.last_us = self.last_us.max(now_us);
        Ok(())
    }

    pub(super) fn is_complete(&self) -> bool {
        self.bytes.len() == self.total
    }

    /// Bytes received so far.
    pub(super) fn received(&self) -> usize {
        self.bytes.len()
    }

    /// When the transfer is dropped: after [`STALL_US`] without a chunk, or
    /// once it has had the time its size allows, whichever comes first.
    pub(super) fn deadline(&self) -> u64 {
        self.last_us.saturating_add(STALL_US).min(self.finish_by_us)
    }
}

/// [`STALL_US`] plus the time `total` bytes take at the minimum rate, so a
/// peer trickling chunks can't hold its reservation forever.
fn time_allowed(total: usize) -> u64 {
    let total = u64::try_from(total).unwrap_or(u64::MAX);
    let at_rate = total.saturating_mul(1_000_000) / MIN_RATE_BYTES_PER_S;
    STALL_US.saturating_add(at_rate)
}
