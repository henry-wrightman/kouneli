//! Reassembling transfers (decision register D8, D26).
//!
//! A start states the total size, and is refused before anything is
//! allocated if it would pass a limit: the size of one transfer, the count
//! from one peer, the count in all, or the bytes reserved in all. Memory then
//! grows only as chunks arrive. A transfer is delivered once its bytes hash
//! to the start's SHA-256, and dropped if no chunk comes for [`STALL_US`].

use std::collections::BTreeMap;

use ami_crypto::{SHA256_LEN, sha256};

use crate::{Frame, Refused, TransferError, TransferLimits};

/// How long a transfer may go without a chunk before it is dropped
/// (*provisional*).
pub const STALL_US: u64 = 120_000_000;

/// What a frame delivered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivered {
    /// An application message.
    Message(Vec<u8>),
    /// A whole transfer, checked against its hash.
    Transfer {
        /// The sender's ID for it.
        id: u32,
        /// The payload.
        payload: Vec<u8>,
    },
    /// The peer refused or dropped one of this end's transfers.
    Refused {
        /// That transfer.
        id: u32,
    },
}

/// Transfers in progress from every peer. `P` names a peer: for now, the
/// link the frames arrive on.
#[derive(Debug)]
pub struct Reassembly<P> {
    limits: TransferLimits,
    partial: BTreeMap<(P, u32), Partial>,
    reserved: usize,
}

#[derive(Debug)]
struct Partial {
    total: usize,
    hash: [u8; SHA256_LEN],
    bytes: Vec<u8>,
    last_us: u64,
}

impl<P: Ord + Copy> Reassembly<P> {
    /// Reassembly within the D8 limits.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_limits(TransferLimits::MAX)
    }

    /// Reassembly within `limits`, which never pass the D8 limits.
    #[must_use]
    pub const fn with_limits(limits: TransferLimits) -> Self {
        Self {
            limits,
            partial: BTreeMap::new(),
            reserved: 0,
        }
    }

    /// Transfers in progress.
    #[must_use]
    pub fn len(&self) -> usize {
        self.partial.len()
    }

    /// Whether no transfer is in progress.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.partial.is_empty()
    }

    /// Bytes reserved by the transfers in progress.
    #[must_use]
    pub const fn reserved_bytes(&self) -> usize {
        self.reserved
    }

    /// Takes a frame from `peer` at `now_us`.
    ///
    /// # Errors
    ///
    /// [`Refused`], with the transfer it named so the caller can send
    /// [`Refused::reply`]. A transfer the refusal names is dropped.
    pub fn receive(
        &mut self,
        peer: P,
        bytes: &[u8],
        now_us: u64,
    ) -> Result<Option<Delivered>, Refused> {
        let frame = Frame::parse(bytes).map_err(|e| Refused::new(None, e))?;
        match frame {
            Frame::Message(message) => Ok(Some(Delivered::Message(message.to_vec()))),
            Frame::Start { id, total, hash } => self.start(peer, id, total, hash, now_us),
            Frame::Chunk { id, data } => self.chunk(peer, id, data, now_us),
            Frame::Abort { id } => {
                self.remove(peer, id);
                Ok(None)
            }
            Frame::Refuse { id } => Ok(Some(Delivered::Refused { id })),
        }
    }

    /// Drops every transfer stalled at `now_us` and returns them.
    pub fn poll(&mut self, now_us: u64) -> Vec<(P, u32)> {
        let stalled: Vec<(P, u32)> = self
            .partial
            .iter()
            .filter(|(_, p)| now_us >= p.last_us.saturating_add(STALL_US))
            .map(|(key, _)| *key)
            .collect();
        for (peer, id) in &stalled {
            self.remove(*peer, *id);
        }
        stalled
    }

    /// When the next transfer stalls, if any is in progress.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        self.partial
            .values()
            .map(|p| p.last_us.saturating_add(STALL_US))
            .min()
    }

    /// Drops every transfer from `peer`, such as when its link closes.
    pub fn drop_peer(&mut self, peer: P) {
        let ids: Vec<u32> = self
            .partial
            .keys()
            .filter(|(p, _)| *p == peer)
            .map(|(_, id)| *id)
            .collect();
        for id in ids {
            self.remove(peer, id);
        }
    }

    fn start(
        &mut self,
        peer: P,
        id: u32,
        total: u32,
        hash: [u8; SHA256_LEN],
        now_us: u64,
    ) -> Result<Option<Delivered>, Refused> {
        let refuse = |reason| Err(Refused::new(Some(id), reason));
        if self.remove(peer, id) {
            return refuse(TransferError::Duplicate);
        }
        let Ok(total) = usize::try_from(total) else {
            return refuse(TransferError::TooLarge {
                max: self.limits.bytes_each(),
            });
        };
        if let Err(reason) = self.check_room(peer, total) {
            return refuse(reason);
        }
        let partial = Partial {
            total,
            hash,
            bytes: Vec::new(),
            last_us: now_us,
        };
        self.reserved = self.reserved.saturating_add(total);
        self.partial.insert((peer, id), partial);
        self.finish_if_complete(peer, id)
    }

    fn check_room(&self, peer: P, total: usize) -> Result<(), TransferError> {
        if total > self.limits.bytes_each() {
            return Err(TransferError::TooLarge {
                max: self.limits.bytes_each(),
            });
        }
        let from_peer = self.partial.keys().filter(|(p, _)| *p == peer).count();
        if from_peer >= self.limits.per_peer() || self.partial.len() >= self.limits.total() {
            return Err(TransferError::TooMany);
        }
        if self.reserved.saturating_add(total) > self.limits.bytes_total() {
            return Err(TransferError::NoRoom);
        }
        Ok(())
    }

    fn chunk(
        &mut self,
        peer: P,
        id: u32,
        data: &[u8],
        now_us: u64,
    ) -> Result<Option<Delivered>, Refused> {
        let Some(partial) = self.partial.get_mut(&(peer, id)) else {
            return Err(Refused::new(Some(id), TransferError::Unknown));
        };
        let room = partial.total.saturating_sub(partial.bytes.len());
        if data.len() > room {
            self.remove(peer, id);
            return Err(Refused::new(Some(id), TransferError::Overrun));
        }
        partial.bytes.extend_from_slice(data);
        partial.last_us = partial.last_us.max(now_us);
        self.finish_if_complete(peer, id)
    }

    /// Delivers the transfer if every byte has arrived and the hash matches.
    fn finish_if_complete(&mut self, peer: P, id: u32) -> Result<Option<Delivered>, Refused> {
        let complete = self
            .partial
            .get(&(peer, id))
            .is_some_and(|p| p.bytes.len() == p.total);
        if !complete {
            return Ok(None);
        }
        let Some(partial) = self.take(peer, id) else {
            return Ok(None);
        };
        if sha256(&partial.bytes) != partial.hash {
            return Err(Refused::new(Some(id), TransferError::Corrupt));
        }
        Ok(Some(Delivered::Transfer {
            id,
            payload: partial.bytes,
        }))
    }

    fn take(&mut self, peer: P, id: u32) -> Option<Partial> {
        let partial = self.partial.remove(&(peer, id))?;
        self.reserved = self.reserved.saturating_sub(partial.total);
        Some(partial)
    }

    fn remove(&mut self, peer: P, id: u32) -> bool {
        self.take(peer, id).is_some()
    }
}

impl<P: Ord + Copy> Default for Reassembly<P> {
    fn default() -> Self {
        Self::new()
    }
}
