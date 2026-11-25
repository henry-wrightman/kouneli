//! The reverse table a transport node keeps of the single packets it
//! forwarded, so their delivery proofs can find the way back (spec §10,
//! decision register D48).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_route::{Millis, REVERSE_PER_INTERFACE, REVERSE_TABLE_MAX, REVERSE_WAIT, ReverseTable};
use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::{IdentityKeys, IdentityPublic};

const NOW: Millis = Millis(1_000);

fn interface(n: u32) -> InterfaceId {
    InterfaceId::new(n)
}

fn signer() -> IdentityPublic {
    IdentityKeys::generate().unwrap().public()
}

/// A distinct packet hash for each `n`, its proof addressed to its start.
fn hash(n: u32) -> [u8; 32] {
    let mut bytes = [0xA5; 32];
    bytes[..4].copy_from_slice(&n.to_le_bytes());
    bytes
}

fn key(hash: &[u8; 32]) -> Destination {
    Destination::from_bytes(hash[..16].try_into().unwrap())
}

fn at(offset: u64) -> Millis {
    Millis(NOW.0.checked_add(offset).unwrap())
}

#[test]
fn a_proof_is_found_only_on_the_interface_its_packet_went_out_on() {
    let mut table = ReverseTable::default();
    let who = signer();
    table.record(hash(1), who, interface(1), interface(2), NOW);
    assert_eq!(table.len(), 1);
    assert!(table.find(&key(&hash(1)), interface(1), NOW).is_none());
    assert!(table.find(&key(&hash(1)), interface(3), NOW).is_none());
    let found = table.find(&key(&hash(1)), interface(2), NOW).unwrap();
    assert_eq!(found.hash(), hash(1));
    assert_eq!(found.signer(), who);
    assert_eq!(found.back(), interface(1));
    assert!(table.find(&key(&hash(2)), interface(2), NOW).is_none());
}

#[test]
fn a_packet_that_turned_back_on_its_interface_is_found_there() {
    let mut table = ReverseTable::default();
    table.record(hash(1), signer(), interface(1), interface(1), NOW);
    let found = table.find(&key(&hash(1)), interface(1), NOW).unwrap();
    assert_eq!(found.back(), interface(1));
}

#[test]
fn an_entry_lasts_as_long_as_the_sender_waits() {
    let mut table = ReverseTable::default();
    table.record(hash(1), signer(), interface(1), interface(2), NOW);
    let last = Millis(NOW.0 + REVERSE_WAIT.0 - 1);
    assert!(table.find(&key(&hash(1)), interface(2), last).is_some());
    assert!(
        table
            .find(
                &key(&hash(1)),
                interface(2),
                NOW.saturating_add(REVERSE_WAIT)
            )
            .is_none()
    );
    // Expired entries go at the next record.
    table.record(
        hash(2),
        signer(),
        interface(1),
        interface(2),
        at(REVERSE_WAIT.0),
    );
    assert_eq!(table.len(), 1);
}

#[test]
fn a_removed_entry_is_found_no_more() {
    let mut table = ReverseTable::default();
    assert!(table.is_empty());
    table.record(hash(1), signer(), interface(1), interface(2), NOW);
    table.record(hash(2), signer(), interface(1), interface(2), NOW);
    assert!(!table.is_empty());
    table.remove(&key(&hash(1)));
    assert!(table.find(&key(&hash(1)), interface(2), NOW).is_none());
    assert!(table.find(&key(&hash(2)), interface(2), NOW).is_some());
    assert_eq!(table.len(), 1);
}

#[test]
fn a_second_record_of_a_packet_does_not_move_it() {
    let mut table = ReverseTable::default();
    let first = signer();
    table.record(hash(1), first, interface(1), interface(2), NOW);
    table.record(hash(1), signer(), interface(3), interface(4), at(1));
    let found = table.find(&key(&hash(1)), interface(2), at(1)).unwrap();
    assert_eq!((found.signer(), found.back()), (first, interface(1)));
    assert!(table.find(&key(&hash(1)), interface(4), at(1)).is_none());
}

#[test]
fn closing_an_interface_forgets_the_packets_on_either_side_of_it() {
    let mut table = ReverseTable::default();
    table.record(hash(1), signer(), interface(1), interface(2), NOW);
    table.record(hash(2), signer(), interface(2), interface(3), NOW);
    table.record(hash(3), signer(), interface(3), interface(4), NOW);
    table.close_interface(interface(2));
    assert_eq!(table.len(), 1);
    assert!(table.find(&key(&hash(3)), interface(4), NOW).is_some());
}

#[test]
fn res_1_a_flood_on_one_interface_evicts_only_its_own_oldest() {
    let mut table = ReverseTable::default();
    table.record(hash(0), signer(), interface(9), interface(2), NOW);
    let who = signer();
    let flood = u32::try_from(REVERSE_PER_INTERFACE).unwrap() + 10;
    for n in 1..=flood {
        table.record(hash(n), who, interface(1), interface(2), at(u64::from(n)));
    }
    assert_eq!(table.len(), REVERSE_PER_INTERFACE + 1);
    let now = at(u64::from(flood));
    assert!(table.find(&key(&hash(0)), interface(2), now).is_some());
    assert!(table.find(&key(&hash(10)), interface(2), now).is_none());
    assert!(table.find(&key(&hash(11)), interface(2), now).is_some());
}

#[test]
fn res_1_the_table_stays_within_its_limit_and_the_fastest_full_share_pays() {
    // Sixteen interfaces fill their shares in turn, so the table is full,
    // and one more record takes from the share that filled last.
    let mut table = ReverseTable::default();
    let who = signer();
    let total = u32::try_from(REVERSE_TABLE_MAX).unwrap() + 1;
    let per = u32::try_from(REVERSE_PER_INTERFACE).unwrap();
    for n in 0..total {
        let from = interface(n / per + 10);
        table.record(hash(n), who, from, interface(1), at(u64::from(n)));
    }
    assert_eq!(table.len(), REVERSE_TABLE_MAX);
    let now = at(u64::from(total));
    let last_full = total - 1 - per;
    assert!(
        table
            .find(&key(&hash(last_full)), interface(1), now)
            .is_none()
    );
    assert!(
        table
            .find(&key(&hash(last_full - 1)), interface(1), now)
            .is_some()
    );
    assert!(
        table
            .find(&key(&hash(last_full + 1)), interface(1), now)
            .is_some()
    );
    assert!(table.find(&key(&hash(0)), interface(1), now).is_some());
    assert!(
        table
            .find(&key(&hash(total - 1)), interface(1), now)
            .is_some()
    );
}

#[test]
fn res_1_a_full_table_takes_from_the_largest_share() {
    // Fifteen interfaces flood their whole share; an honest one with a few
    // older entries keeps them while the table is full.
    let mut table = ReverseTable::default();
    let who = signer();
    for n in 0..4 {
        table.record(hash(n), who, interface(1), interface(2), at(u64::from(n)));
    }
    let per = u32::try_from(REVERSE_PER_INTERFACE).unwrap();
    let flood = u32::try_from(REVERSE_TABLE_MAX).unwrap() + per;
    for n in 0..flood {
        let from = interface(n % 16 + 10);
        table.record(
            hash(n + 100),
            who,
            from,
            interface(2),
            at(u64::from(n) + 10),
        );
    }
    assert_eq!(table.len(), REVERSE_TABLE_MAX);
    let now = at(u64::from(flood) + 10);
    for n in 0..4 {
        assert!(table.find(&key(&hash(n)), interface(2), now).is_some());
    }
}

#[test]
fn res_1_removed_entries_leave_both_limits_whole() {
    let mut table = ReverseTable::default();
    let who = signer();
    let per = u32::try_from(REVERSE_PER_INTERFACE).unwrap();
    for n in 0..per {
        table.record(hash(n), who, interface(1), interface(2), at(u64::from(n)));
    }
    for n in (0..per).step_by(2) {
        table.remove(&key(&hash(n)));
    }
    for n in per..per * 3 {
        table.record(hash(n), who, interface(1), interface(2), at(u64::from(n)));
    }
    assert_eq!(table.len(), REVERSE_PER_INTERFACE);
    let start = per * 3;
    let total = u32::try_from(REVERSE_TABLE_MAX).unwrap() * 2;
    for n in start..start + total {
        let from = interface(n % 32 + 2);
        table.record(hash(n), who, from, interface(2), at(u64::from(n)));
    }
    assert_eq!(table.len(), REVERSE_TABLE_MAX);
}
