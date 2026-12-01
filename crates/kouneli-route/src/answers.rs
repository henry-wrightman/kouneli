//! What a transport node answers path requests with (spec §8, decision
//! register D45): for each path, the relayed copy of the announce it came
//! from, the one the node rebroadcast or would have. A neighbour that heard
//! that copy takes the answer as a duplicate, so answering spends none of
//! the destination's announce rate there (D20, D44). Bounded like the path
//! table, forgetting the least recently kept copy first.

use std::sync::Arc;

use kouneli_types::Destination;
use kouneli_types::limits::MTU;
use kouneli_wire::{CONTEXT_PATH_RESPONSE, Packet, RANDOM_HASH_LEN};

use crate::Millis;
use crate::lru::LruMap;

#[derive(Debug)]
struct Kept {
    random_hash: [u8; RANDOM_HASH_LEN],
    bytes: Arc<[u8]>,
}

#[derive(Debug)]
pub(crate) struct Answers {
    copies: LruMap<Destination, Kept>,
}

impl Answers {
    pub(crate) const fn new(max: usize) -> Self {
        Self {
            copies: LruMap::new(max),
        }
    }

    /// Keeps `bytes`, the relayed copy of `destination`'s announce with
    /// `random_hash`, replacing any earlier one.
    pub(crate) fn keep(
        &mut self,
        destination: Destination,
        random_hash: [u8; RANDOM_HASH_LEN],
        bytes: &Arc<[u8]>,
        now: Millis,
    ) {
        let kept = Kept {
            random_hash,
            bytes: Arc::clone(bytes),
        };
        self.copies.insert(destination, kept, now);
    }

    /// The kept copy of `destination`'s announce with `random_hash`, marked
    /// as a path response. `None` if the copy kept is of another announce,
    /// so an answer never gives an older route than the path holds.
    /// The relayed copy kept for `destination`'s announce with
    /// `random_hash`, as it was relayed.
    pub(crate) fn kept(
        &self,
        destination: &Destination,
        random_hash: [u8; RANDOM_HASH_LEN],
    ) -> Option<Arc<[u8]>> {
        self.copies
            .get(destination)
            .filter(|kept| kept.random_hash == random_hash)
            .map(|kept| Arc::clone(&kept.bytes))
    }

    pub(crate) fn response(
        &self,
        destination: &Destination,
        random_hash: [u8; RANDOM_HASH_LEN],
    ) -> Option<Arc<[u8]>> {
        let kept = self
            .copies
            .get(destination)
            .filter(|kept| kept.random_hash == random_hash)?;
        let packet = Packet::parse(&kept.bytes, MTU).ok()?;
        let bytes = Packet {
            context: CONTEXT_PATH_RESPONSE,
            ..packet
        }
        .encode(MTU)
        .ok()?;
        Some(bytes.into())
    }

    pub(crate) fn len(&self) -> usize {
        self.copies.len()
    }
}
