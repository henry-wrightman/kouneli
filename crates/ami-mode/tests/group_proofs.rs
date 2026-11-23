//! Ranks, reply slots, the deadline and proofs (ADR 0016 decision 5): a
//! member's rank among the expected members, its slot, when the sender
//! stops waiting, a proof checked once against the right member's identity,
//! and the airtime budget that caps what proofs cost a member.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use ami_mode::{
    GROUP_PROOF_PAYLOAD_LEN, PROOFS_MAX, ProofBudget, ProofWait, deadline, expected_map,
    member_index, prove, rank, slot,
};
use ami_types::Destination;
use ami_wire::{IdentityKeys, IdentityPublic};

#[test]
fn a_rank_counts_the_expected_members_before_it() {
    let map = expected_map([1, 4, 5, 63, 64, 99]);
    assert_eq!(map, (1 << 1) | (1 << 4) | (1 << 5) | (1 << 63));
    let ranks: Vec<_> = (0..65)
        .filter_map(|i| rank(map, i).map(|r| (i, r)))
        .collect();
    assert_eq!(ranks, [(1, 0), (4, 1), (5, 2), (63, 3)]);
    assert_eq!(rank(u64::MAX, 63), Some(63));
    assert_eq!(rank(u64::MAX, 64), None);
    let members: Vec<Destination> = (0..70).map(|b| Destination::from_bytes([b; 16])).collect();
    assert_eq!(member_index(&members, &members[5]), Some(5));
    assert_eq!(member_index(&members, &members[63]), Some(63));
    assert_eq!(member_index(&members, &members[64]), None, "past the map");
    assert_eq!(
        member_index(&members, &Destination::from_bytes([200; 16])),
        None
    );
}

#[test]
fn each_rank_has_its_slot_and_the_deadline_allows_one_more_and_the_backoff() {
    assert_eq!(slot(10_000, 1_320, 0), (10_000, 11_320));
    assert_eq!(slot(10_000, 1_320, 2), (12_640, 13_960));
    // 20 expected at SF10: about 26 s after the packet ends.
    let twenty = expected_map(0..20);
    assert_eq!(
        deadline(10_000, 1_320, twenty, 1_600),
        10_000 + 21 * 1_320 + 1_600
    );
    assert_eq!(slot(u64::MAX, 1, 9).1, u64::MAX);
    assert_eq!(deadline(u64::MAX, 1, 1, 1), u64::MAX);
}

/// Three expected members, by rank, and their keys.
fn three() -> (Vec<IdentityKeys>, Vec<(Destination, IdentityPublic)>) {
    let keys: Vec<IdentityKeys> = (0..3).map(|_| IdentityKeys::generate().unwrap()).collect();
    let expected = keys
        .iter()
        .enumerate()
        .map(|(i, k)| {
            (
                Destination::from_bytes([u8::try_from(i).unwrap(); 16]),
                k.public(),
            )
        })
        .collect();
    (keys, expected)
}

#[test]
fn a_proof_counts_once_and_only_from_the_member_with_its_rank() {
    let (keys, expected) = three();
    let hash = [7; 32];
    let mut wait = ProofWait::new(hash, 30_000, expected.clone()).unwrap();
    assert_eq!((wait.hash(), wait.deadline()), (&hash, 30_000));
    let proof = prove(&keys[1], &hash, 1);
    assert_eq!(proof.len(), GROUP_PROOF_PAYLOAD_LEN);
    assert_eq!(proof[64], 1);
    // Another member's rank, another packet, or a truncated proof: nothing.
    assert_eq!(wait.take(&prove(&keys[1], &hash, 2)), None);
    assert_eq!(wait.take(&prove(&keys[1], &[8; 32], 1)), None);
    assert_eq!(wait.take(&proof[..64]), None);
    assert_eq!(wait.take(&prove(&keys[1], &hash, 3)), None, "no such rank");
    let mut longer = proof.to_vec();
    longer.push(0);
    assert_eq!(wait.take(&longer), None);
    assert_eq!(wait.take(&proof), Some(expected[1].0));
    assert_eq!(wait.take(&proof), None, "once");
    assert_eq!(wait.missed(), [expected[0].0, expected[2].0]);
    assert!(!wait.all_proven());
    for rank in [0, 2] {
        let proof = prove(&keys[usize::from(rank)], &hash, rank);
        assert!(wait.take(&proof).is_some());
    }
    assert!(wait.all_proven());
    assert!(wait.missed().is_empty());
}

#[test]
fn res_1_a_wait_holds_at_most_63_members() {
    assert_eq!(PROOFS_MAX, 63);
    let identity = IdentityKeys::generate().unwrap().public();
    let member = |b: u8| (Destination::from_bytes([b; 16]), identity);
    let full: Vec<_> = (0..63).map(member).collect();
    assert!(ProofWait::new([0; 32], 0, full.clone()).is_some());
    let mut over = full;
    over.push(member(63));
    assert!(ProofWait::new([0; 32], 0, over).is_none());
    assert!(ProofWait::new([0; 32], 0, Vec::new()).is_none());
}

#[test]
fn group_proofs_spend_at_most_their_budget_an_hour() {
    let ms = Duration::from_millis;
    // 9 s an hour: 1% of an hour, a quarter of it for proofs.
    let mut budget = ProofBudget::new(ms(9_000), 0);
    let mut proofs = 0;
    while budget.spend(0, ms(1_000)) {
        proofs += 1;
    }
    assert_eq!(proofs, 9);
    assert!(
        !budget.spend(399_999, ms(1_000)),
        "refills at the rate, not before"
    );
    assert!(budget.spend(400_000, ms(1_000)));
    assert!(!budget.spend(400_000, ms(1)));
    // An idle hour refills it, never past the budget.
    let later = 400_000 + 2 * 3_600_000;
    assert!(budget.spend(later, ms(9_000)));
    assert!(!budget.spend(later, ms(1)));
    // A clock that went back refills nothing, and takes nothing back.
    assert!(!budget.spend(0, ms(1)));
    assert!(ProofBudget::new(ms(1_000), 5).spend(5, ms(1_000)));
}
