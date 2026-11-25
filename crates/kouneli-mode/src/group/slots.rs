//! Ranks, reply slots and the deadline (ADR 0016 decision 5). Times are in
//! milliseconds on the caller's clock.
//!
//! The map's bit `i` stands for the group's `i`th member, its destinations
//! in ascending order. A member's rank is its place among the expected
//! members, so ranks run without a gap and no slot stands empty.

use core::time::Duration;

use kouneli_types::Destination;

/// The position of `member` among `members` in ascending order, as a group
/// holds them, whatever order they are given in; `None` if it isn't one or
/// is past the map's 64 bits.
#[must_use]
pub fn member_index(members: &[Destination], member: &Destination) -> Option<usize> {
    if !members.contains(member) {
        return None;
    }
    let below = members.iter().filter(|other| *other < member).count();
    Some(below).filter(|i| *i < 64)
}

/// The map of the members at `indices`. An index past 64 is left out.
#[must_use]
pub fn expected_map(indices: impl IntoIterator<Item = usize>) -> u64 {
    indices
        .into_iter()
        .filter_map(|i| u32::try_from(i).ok())
        .filter_map(|i| 1_u64.checked_shl(i))
        .fold(0, |map, bit| map | bit)
}

/// The rank of the member at `index`: how many expected members come before
/// it, if it is expected.
#[must_use]
pub fn rank(expected: u64, index: usize) -> Option<u8> {
    let shift = u32::try_from(index).ok()?;
    let bit = 1_u64.checked_shl(shift)?;
    if expected & bit == 0 {
        return None;
    }
    let below = expected & bit.wrapping_sub(1);
    u8::try_from(below.count_ones()).ok()
}

/// The slot of `rank`, from its start to its end, after a packet that ended
/// at `end`.
#[must_use]
pub fn slot(end: u64, slot_ms: u16, rank: u8) -> (u64, u64) {
    let length = u64::from(slot_ms);
    let start = end.saturating_add(length.saturating_mul(u64::from(rank)));
    (start, start.saturating_add(length))
}

/// When the sender stops waiting for proofs of a packet that ended at
/// `end`: a slot for each expected member, the access rule's longest
/// backoff, and one more slot.
#[must_use]
pub fn deadline(end: u64, slot_ms: u16, expected: u64, max_backoff: Duration) -> u64 {
    let slots = u64::from(expected.count_ones()).saturating_add(1);
    let backoff = u64::try_from(max_backoff.as_millis()).unwrap_or(u64::MAX);
    end.saturating_add(u64::from(slot_ms).saturating_mul(slots))
        .saturating_add(backoff)
}
