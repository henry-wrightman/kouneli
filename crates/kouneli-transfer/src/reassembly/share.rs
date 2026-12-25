//! Fair shares between peers (ADR 0020). When a start doesn't fit, a peer
//! within its share may take room from peers over theirs: the limits over
//! the peers with transfers in progress, the newcomer counted. A peer at or
//! under its share is never dropped from, and a peer holding no more than a
//! hundredth of the byte limit is never over it, so keeping every peer out
//! takes about a hundred peers or more.

use std::collections::BTreeMap;

use super::Partial;
use crate::{TransferError, TransferLimits};

/// A peer holding no more than the byte limit over this is within its
/// share, however many peers there are.
const BYTE_SHARE_FLOOR_DIVISOR: usize = 100;

/// What one peer holds.
#[derive(Clone, Copy, Debug, Default)]
struct Held {
    count: usize,
    bytes: usize,
}

/// Each peer's share of the places and bytes.
#[derive(Clone, Copy, Debug)]
struct Shares {
    places: usize,
    bytes: usize,
}

/// The transfers to drop so `peer`'s new transfer of `total` bytes fits:
/// none if it fits already. The caller has checked the size and `peer`'s
/// own limits.
///
/// # Errors
///
/// [`TransferError::TooMany`] or [`TransferError::NoRoom`] when it doesn't
/// fit and the room can't fairly be made.
pub(super) fn make_room<P: Ord + Copy>(
    partial: &BTreeMap<(P, u32), Partial>,
    limits: &TransferLimits,
    reserved: usize,
    peer: P,
    total: usize,
) -> Result<Vec<(P, u32)>, TransferError> {
    let mut places_left = limits.total().saturating_sub(partial.len());
    let mut bytes_left = limits.bytes_total().saturating_sub(reserved);
    let short = |places: usize, bytes: usize| {
        if places == 0 {
            Some(TransferError::TooMany)
        } else if bytes < total {
            Some(TransferError::NoRoom)
        } else {
            None
        }
    };
    let Some(first) = short(places_left, bytes_left) else {
        return Ok(Vec::new());
    };
    let mut held = held_by_peer(partial);
    let shares = shares(limits, &held, peer);
    let own = held.get(&peer).copied().unwrap_or_default();
    if own.count.saturating_add(1) > shares.places || own.bytes.saturating_add(total) > shares.bytes
    {
        return Err(first);
    }
    let mut dropped = Vec::new();
    while let Some(reason) = short(places_left, bytes_left) {
        let victim = pick_victim(&held, shares, peer, reason).ok_or(first)?;
        let (key, size) = least_progressed(partial, victim, &dropped).ok_or(first)?;
        if let Some(h) = held.get_mut(&victim) {
            h.count = h.count.saturating_sub(1);
            h.bytes = h.bytes.saturating_sub(size);
        }
        places_left = places_left.saturating_add(1);
        bytes_left = bytes_left.saturating_add(size);
        dropped.push(key);
    }
    Ok(dropped)
}

fn held_by_peer<P: Ord + Copy>(partial: &BTreeMap<(P, u32), Partial>) -> BTreeMap<P, Held> {
    let mut held: BTreeMap<P, Held> = BTreeMap::new();
    for ((p, _), transfer) in partial {
        let h = held.entry(*p).or_default();
        h.count = h.count.saturating_add(1);
        h.bytes = h.bytes.saturating_add(transfer.total);
    }
    held
}

/// The shares with `newcomer` counted among the peers.
fn shares<P: Ord>(limits: &TransferLimits, held: &BTreeMap<P, Held>, newcomer: P) -> Shares {
    let peers = held
        .len()
        .saturating_add(usize::from(!held.contains_key(&newcomer)));
    let floor = limits.bytes_total() / BYTE_SHARE_FLOOR_DIVISOR;
    Shares {
        places: limits.total().checked_div(peers).unwrap_or(0).max(1),
        bytes: limits
            .bytes_total()
            .checked_div(peers)
            .unwrap_or(0)
            .max(floor),
    }
}

/// The peer other than `newcomer` furthest over its share of what is
/// short, if any is over it.
fn pick_victim<P: Ord + Copy>(
    held: &BTreeMap<P, Held>,
    shares: Shares,
    newcomer: P,
    short: TransferError,
) -> Option<P> {
    held.iter()
        .filter(|(p, _)| **p != newcomer)
        .filter_map(|(p, h)| {
            let excess = if short == TransferError::TooMany {
                h.count.saturating_sub(shares.places)
            } else {
                h.bytes.saturating_sub(shares.bytes)
            };
            (excess > 0).then_some((excess, *p))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
        .map(|(_, p)| p)
}

/// `peer`'s transfer with the fewest bytes received, the newest of those,
/// leaving out any already picked, and its stated size.
fn least_progressed<P: Ord + Copy>(
    partial: &BTreeMap<(P, u32), Partial>,
    peer: P,
    picked: &[(P, u32)],
) -> Option<((P, u32), usize)> {
    partial
        .iter()
        .filter(|(key, _)| key.0 == peer && !picked.contains(key))
        .min_by(|a, b| {
            let (ka, pa) = a;
            let (kb, pb) = b;
            pa.received()
                .cmp(&pb.received())
                .then_with(|| kb.1.cmp(&ka.1))
        })
        .map(|(key, p)| (*key, p.total))
}
