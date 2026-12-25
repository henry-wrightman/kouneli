//! Reassembling transfers (decision register D8, D26).
//!
//! A start states the total size, and is refused before anything is
//! allocated if it would pass a limit: the size of one transfer, the count or
//! bytes from one peer, or the count or bytes in all. Memory then grows with
//! the chunks, never past the stated size. A transfer is delivered once its
//! bytes hash to the start's SHA-256, and dropped if it stalls or takes
//! longer than its size allows.
//!
//! Each peer's transfer IDs must increase and are never reused, so a stale
//! refusal can't name a newer transfer. A refusal is sent at most once per
//! ID, and only for an ID that was started, so junk chunks earn no replies.
//!
//! A start that doesn't fit may drop transfers from peers over their fair
//! share (ADR 0020, [`share`]). The caller sends each a refusal.

mod partial;
mod share;

use std::collections::BTreeMap;

use kouneli_crypto::{SHA256_LEN, sha256};

use crate::{Frame, Refused, TransferError, TransferLimits};
use partial::Partial;

/// How long a transfer may go without a chunk before it is dropped
/// (*provisional*).
pub const STALL_US: u64 = 120_000_000;

/// The slowest average rate a transfer may take, in bytes a second: one
/// takes at most [`STALL_US`] plus its size at this rate (*provisional*).
pub const MIN_RATE_BYTES_PER_S: u64 = 512;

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
    /// The peer has the whole of one of this end's transfers, and queued it
    /// (D137, D138).
    Received {
        /// That transfer.
        id: u32,
    },
    /// The peer takes this end's messages up to `span` ahead on its link
    /// (ADR 0020).
    Window {
        /// The span, in messages.
        span: u16,
    },
}

/// Transfers in progress from every peer. `P` names a peer: for now, the
/// link the frames arrive on. The caller drops a peer's state with
/// [`Reassembly::drop_peer`] when its link closes, which bounds the peers
/// tracked by the links the caller holds.
#[derive(Debug)]
pub struct Reassembly<P> {
    limits: TransferLimits,
    partial: BTreeMap<(P, u32), Partial>,
    peers: BTreeMap<P, PeerIds>,
    reserved: usize,
    /// Transfers dropped to make room for others, not yet reported.
    dropped: Vec<(P, u32)>,
}

/// The IDs a peer has used: the highest started, and the last refused.
#[derive(Clone, Copy, Debug, Default)]
struct PeerIds {
    highest: Option<u32>,
    refused: Option<u32>,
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
            peers: BTreeMap::new(),
            reserved: 0,
            dropped: Vec::new(),
        }
    }

    /// Whether `peer` has a transfer in progress.
    #[must_use]
    pub fn holds(&self, peer: P) -> bool {
        self.partial
            .range((peer, 0)..=(peer, u32::MAX))
            .next()
            .is_some()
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

    /// Takes a frame from `peer` at `now_us`. A start may drop other
    /// peers' transfers to make room; the caller sends each of
    /// [`Reassembly::take_dropped`] a refusal.
    ///
    /// # Errors
    ///
    /// [`Refused`]. A transfer it names is dropped, and the caller sends
    /// [`Refused::reply`] when there is one.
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
                self.take(peer, id);
                Ok(None)
            }
            Frame::Refuse { id } => Ok(Some(Delivered::Refused { id })),
            Frame::Received { id } => Ok(Some(Delivered::Received { id })),
            Frame::Window { span } => Ok(Some(Delivered::Window { span })),
        }
    }

    /// Transfers dropped to make room for others since last asked. The
    /// caller sends the peer a [`Frame::Refuse`] for each.
    pub fn take_dropped(&mut self) -> Vec<(P, u32)> {
        std::mem::take(&mut self.dropped)
    }

    /// Drops every transfer that stalled or ran out of time at `now_us`, and
    /// returns them, with any dropped to make room and not yet taken. The
    /// caller sends the peer a [`Frame::Refuse`] for each.
    pub fn poll(&mut self, now_us: u64) -> Vec<(P, u32)> {
        let mut expired: Vec<(P, u32)> = self
            .partial
            .iter()
            .filter(|(_, p)| now_us >= p.deadline())
            .map(|(key, _)| *key)
            .collect();
        for &(peer, id) in &expired {
            self.take(peer, id);
            self.mark_refused(peer, id);
        }
        expired.append(&mut self.dropped);
        expired
    }

    /// When the next transfer stalls or runs out of time, if any is in
    /// progress.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        self.partial.values().map(Partial::deadline).min()
    }

    /// Drops every transfer and ID from `peer`, such as when its link closes.
    pub fn drop_peer(&mut self, peer: P) {
        let ids: Vec<u32> = self
            .partial
            .keys()
            .filter(|(p, _)| *p == peer)
            .map(|(_, id)| *id)
            .collect();
        for id in ids {
            self.take(peer, id);
        }
        self.peers.remove(&peer);
    }

    fn start(
        &mut self,
        peer: P,
        id: u32,
        total: u32,
        hash: [u8; SHA256_LEN],
        now_us: u64,
    ) -> Result<Option<Delivered>, Refused> {
        let ids = self.peers.get(&peer).copied().unwrap_or_default();
        let increases = ids.highest.is_none_or(|highest| id > highest);
        self.peers.insert(
            peer,
            PeerIds {
                highest: Some(ids.highest.map_or(id, |h| h.max(id))),
                ..ids
            },
        );
        let checked = if increases {
            usize::try_from(total)
                .map_err(|_| TransferError::TooLarge {
                    max: self.limits.bytes_each(),
                })
                .and_then(|total| self.check_room(peer, total, hash).map(|room| (total, room)))
        } else {
            self.take(peer, id);
            Err(TransferError::Duplicate)
        };
        let (total, room) = checked.map_err(|reason| self.refuse(peer, id, reason))?;
        for (other, dropped) in room {
            self.take(other, dropped);
            self.mark_refused(other, dropped);
            if self.dropped.len() < self.limits.total() {
                self.dropped.push((other, dropped));
            }
        }
        self.reserved = self.reserved.saturating_add(total);
        self.partial
            .insert((peer, id), Partial::new(total, hash, now_us));
        self.finish_if_complete(peer, id)
    }

    /// Checks the size and `peer`'s own limits, and returns the transfers
    /// to drop from peers over their share to make room in all.
    fn check_room(
        &self,
        peer: P,
        total: usize,
        hash: [u8; SHA256_LEN],
    ) -> Result<Vec<(P, u32)>, TransferError> {
        if total > self.limits.bytes_each() {
            return Err(TransferError::TooLarge {
                max: self.limits.bytes_each(),
            });
        }
        let (count, bytes) = self
            .partial
            .iter()
            .filter(|((p, _), _)| *p == peer)
            .fold((0_usize, 0_usize), |(n, b), (_, t)| {
                (n.saturating_add(1), b.saturating_add(t.total))
            });
        if count >= self.limits.per_peer() {
            return Err(TransferError::TooMany);
        }
        if bytes.saturating_add(total) > self.limits.bytes_per_peer() {
            return Err(TransferError::NoRoom);
        }
        // An empty transfer is whole at once and gives its place straight
        // back, so it never makes room.
        if total == 0 {
            if sha256(&[]) != hash {
                return Err(TransferError::Corrupt);
            }
            if self.partial.len() >= self.limits.total() {
                return Err(TransferError::TooMany);
            }
            return Ok(Vec::new());
        }
        share::make_room(&self.partial, &self.limits, self.reserved, peer, total)
    }

    fn chunk(
        &mut self,
        peer: P,
        id: u32,
        data: &[u8],
        now_us: u64,
    ) -> Result<Option<Delivered>, Refused> {
        let Some(partial) = self.partial.get_mut(&(peer, id)) else {
            return Err(self.refuse(peer, id, TransferError::Unknown));
        };
        if let Err(reason) = partial.append(data, now_us) {
            self.take(peer, id);
            return Err(self.refuse(peer, id, reason));
        }
        self.finish_if_complete(peer, id)
    }

    /// Delivers the transfer if every byte has arrived and the hash matches.
    fn finish_if_complete(&mut self, peer: P, id: u32) -> Result<Option<Delivered>, Refused> {
        let complete = self
            .partial
            .get(&(peer, id))
            .is_some_and(Partial::is_complete);
        if !complete {
            return Ok(None);
        }
        let Some(partial) = self.take(peer, id) else {
            return Ok(None);
        };
        if sha256(&partial.bytes) != partial.hash {
            return Err(self.refuse(peer, id, TransferError::Corrupt));
        }
        Ok(Some(Delivered::Transfer {
            id,
            payload: partial.bytes,
        }))
    }

    /// A refusal for `id`, with a reply only if `peer` started that ID and it
    /// hasn't been refused already.
    fn refuse(&mut self, peer: P, id: u32, reason: TransferError) -> Refused {
        let ids = self.peers.get(&peer).copied().unwrap_or_default();
        let started = ids.highest.is_some_and(|highest| id <= highest);
        if !started || ids.refused == Some(id) {
            return Refused::new(None, reason);
        }
        self.mark_refused(peer, id);
        Refused::new(Some(id), reason)
    }

    fn mark_refused(&mut self, peer: P, id: u32) {
        if let Some(ids) = self.peers.get_mut(&peer) {
            ids.refused = Some(id);
        }
    }

    fn take(&mut self, peer: P, id: u32) -> Option<Partial> {
        let partial = self.partial.remove(&(peer, id))?;
        self.reserved = self.reserved.saturating_sub(partial.total);
        Some(partial)
    }
}

impl<P: Ord + Copy> Default for Reassembly<P> {
    fn default() -> Self {
        Self::new()
    }
}
