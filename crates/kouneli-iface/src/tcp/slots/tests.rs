//! The slots' limits and eviction (D119, D122).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::Slots;

const A: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
const B: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));

/// An address in the IPv6 block `2001:db8:<site>:<subnet>::/64`.
fn v6(site: u16, subnet: u16, host: u16) -> IpAddr {
    IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, site, subnet, 0, 0, 0, host))
}

#[test]
fn res_1_slots_stay_within_both_limits_and_come_back() {
    let slots = Slots::new(3, 2, 8);
    let a1 = slots.reserve(A).unwrap();
    let a2 = slots.reserve(A).unwrap();
    assert!(slots.reserve(A).is_none());
    let b1 = slots.reserve(B).unwrap();
    assert!(slots.reserve(B).is_none());
    drop(a1);
    assert!(slots.reserve(B).is_some());
    drop((a2, b1));
    assert_eq!(super::lock(&slots.counts).total, 0);
    assert!(super::lock(&slots.counts).by_address.is_empty());
}

#[test]
fn an_ipv6_slash_64_counts_as_one_address() {
    let slots = Slots::new(16, 2, 8);
    let held = [slots.reserve(v6(1, 1, 1)), slots.reserve(v6(1, 1, 2))];
    assert!(held.iter().all(Option::is_some));
    assert!(slots.reserve(v6(1, 1, 3)).is_none(), "the same /64");
    assert!(slots.reserve(v6(1, 2, 1)).is_some(), "the next /64");
}

#[test]
fn an_ipv6_slash_48_holds_at_most_its_share() {
    let slots = Slots::new(16, 2, 3);
    let held: Vec<_> = (1..=3).map(|n| slots.reserve(v6(1, n, 1))).collect();
    assert!(held.iter().all(Option::is_some));
    assert!(slots.reserve(v6(1, 4, 1)).is_none(), "the same /48");
    assert!(slots.reserve(v6(2, 1, 1)).is_some(), "another /48");
    drop(held);
    assert!(slots.reserve(v6(1, 4, 1)).is_some(), "given back");
}

/// Whether `a` and `b` share a block: with room for one connection from
/// each block or site, `b` is refused while `a` holds its slot.
fn shared(a: &str, b: &str, per_address: usize, per_site: usize) -> bool {
    let slots = Slots::new(16, per_address, per_site);
    let held = slots.reserve(a.parse().unwrap());
    assert!(held.is_some());
    slots.reserve(b.parse().unwrap()).is_none()
}

#[test]
fn blocks_are_exactly_a_slash_64_and_sites_a_slash_48() {
    // Bits just inside and just outside each prefix.
    assert!(shared("2001:db8:1:1::1", "2001:db8:1:1:8000::", 1, 8));
    assert!(!shared(
        "2001:db8:1:0:ffff:ffff:ffff:ffff",
        "2001:db8:1:1::",
        1,
        8
    ));
    assert!(shared("2001:db8:1::", "2001:db8:1:ffff::", 8, 1));
    assert!(!shared("2001:db8:0:ffff::", "2001:db8:1::", 8, 1));
}

#[test]
fn an_ipv4_mapped_address_counts_as_its_ipv4_address() {
    let slots = Slots::new(16, 1, 1);
    let mapped = |last| IpAddr::V6(Ipv4Addr::new(10, 0, 0, last).to_ipv6_mapped());
    let held = slots.reserve(mapped(1));
    assert!(held.is_some());
    assert!(slots.reserve(A).is_none(), "the same address");
    assert!(slots.reserve(mapped(2)).is_some(), "not one IPv6 block");
}

#[test]
fn ipv4_addresses_have_no_site_limit() {
    let slots = Slots::new(16, 1, 1);
    let held = [slots.reserve(A), slots.reserve(B)];
    assert!(held.iter().all(Option::is_some), "not one /16 or /24");
}

fn v4(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn evicted(slot: &super::Slot) -> bool {
    super::lock(&slot.closer.0).0
}

#[test]
fn a_full_acceptor_evicts_the_newest_of_its_most_crowded_group() {
    let slots = Slots::new(3, 4, 8);
    let held: Vec<_> = ["10.0.0.1", "10.0.255.2", "10.1.0.1"]
        .map(|address| slots.reserve(v4(address)).unwrap())
        .into();
    let newcomer = slots.reserve(v4("10.2.0.1"));
    assert!(newcomer.is_some(), "its group would hold 1 of 3");
    let closed: Vec<bool> = held.iter().map(evicted).collect();
    assert_eq!(closed, [false, true, false], "10.0/16's newest");
    assert!(slots.reserve(v4("10.3.0.1")).is_none(), "no group holds 2");
    drop(held);
    assert_eq!(super::lock(&slots.counts).total, 1, "evicted once only");
}

#[test]
fn a_tie_evicts_the_newest_among_the_most_crowded() {
    let slots = Slots::new(4, 4, 8);
    let held: Vec<_> = ["10.0.0.1", "10.1.0.1", "10.1.0.2", "10.0.0.2"]
        .map(|address| slots.reserve(v4(address)).unwrap())
        .into();
    assert!(slots.reserve(v4("10.1.0.3")).is_none(), "its own group");
    assert!(slots.reserve(v4("10.2.0.1")).is_some());
    let closed: Vec<bool> = held.iter().map(evicted).collect();
    assert_eq!(closed, [false, false, false, true]);
}

#[test]
fn ipv6_groups_are_slash_32s() {
    let slots = Slots::new(2, 4, 8);
    // Site 0 and subnet 0 too: the group is the top 32 bits, not the next.
    let held = [v6(0, 0, 1), v6(1, 0, 1)].map(|a| slots.reserve(a).unwrap());
    let same = "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap();
    assert!(slots.reserve(same).is_none(), "2001:db8::/32 again");
    assert!(slots.reserve("2001:db9::1".parse().unwrap()).is_some());
    assert!(evicted(&held[1]) && !evicted(&held[0]));
}

#[test]
fn the_other_limits_refuse_before_any_eviction() {
    let slots = Slots::new(4, 1, 8);
    let held: Vec<_> = ["10.0.0.1", "10.0.0.2", "10.0.0.3", "10.1.0.1"]
        .map(|address| slots.reserve(v4(address)).unwrap())
        .into();
    assert!(slots.reserve(v4("10.1.0.1")).is_none(), "address full");
    assert!(!held.iter().any(evicted));
}

#[test]
fn every_count_comes_back() {
    let slots = Slots::new(16, 4, 8);
    let held: Vec<_> = [A, v6(1, 1, 1), v6(1, 2, 1), v6(1, 2, 2)]
        .into_iter()
        .map(|address| slots.reserve(address))
        .collect();
    assert!(held.iter().all(Option::is_some));
    drop(held);
    let counts = super::lock(&slots.counts);
    assert_eq!(counts.total, 0);
    assert!(counts.by_address.is_empty() && counts.by_site.is_empty());
}

/// Slots with `kept` of `total` for 10.0.0.0/16.
fn keeping(total: usize, per_address: usize, kept: usize) -> Slots {
    let peers = super::super::PeerList::parse("10.0.0.0/16").unwrap();
    Slots::new(total, per_address, 8).keeping(kept, std::sync::Arc::new(peers))
}

#[test]
fn others_never_take_a_kept_slot() {
    let slots = keeping(3, 4, 1);
    let shared = ["10.1.0.1", "10.2.0.1"].map(|a| slots.reserve(v4(a)).unwrap());
    assert!(
        slots.reserve(v4("10.3.0.1")).is_none(),
        "only the kept slot is free"
    );
    let listed = slots.reserve(v4("10.0.0.1"));
    assert!(listed.is_some() && !shared.iter().any(evicted));
    assert!(
        slots.reserve(v4("10.0.0.2")).is_none(),
        "every slot is held"
    );
}

#[test]
fn listed_peers_are_not_evicted_for_others() {
    let slots = keeping(2, 4, 0);
    let listed = ["10.0.0.1", "10.0.0.2"].map(|a| slots.reserve(v4(a)).unwrap());
    assert!(slots.reserve(v4("10.1.0.1")).is_none(), "nothing to evict");
    assert!(!listed.iter().any(evicted));
}

#[test]
fn a_listed_peer_evicts_others_as_any_newcomer_does() {
    let slots = keeping(3, 4, 1);
    let others = ["10.1.0.1", "10.1.0.2"].map(|a| slots.reserve(v4(a)).unwrap());
    let _kept = slots.reserve(v4("10.0.0.1")).unwrap();
    let newcomer = slots.reserve(v4("10.0.0.2"));
    assert!(newcomer.is_some(), "10.1/16 holds the most");
    assert_eq!(others.each_ref().map(evicted), [false, true]);
    assert!(
        slots.reserve(v4("10.0.0.3")).is_none(),
        "no group holds 2 of the others"
    );
}

#[test]
fn with_every_slot_kept_only_listed_peers_get_in() {
    for kept in [2, 3] {
        let slots = keeping(2, 4, kept);
        assert!(slots.reserve(v4("10.1.0.1")).is_none(), "kept {kept}");
        let listed = [slots.reserve(v4("10.0.0.1")), slots.reserve(v4("10.0.0.2"))];
        assert!(listed.iter().all(Option::is_some), "kept {kept}");
    }
}

#[test]
fn listed_peers_keep_the_address_limit() {
    let slots = keeping(4, 1, 2);
    let held = slots.reserve(v4("10.0.0.1"));
    assert!(held.is_some() && slots.reserve(v4("10.0.0.1")).is_none());
}

#[test]
fn a_listed_peer_in_a_shared_slot_stays_and_its_count_comes_back() {
    let slots = keeping(3, 4, 1);
    let listed = ["10.0.0.1", "10.0.0.2"].map(|a| slots.reserve(v4(a)).unwrap());
    let other = slots.reserve(v4("10.1.0.1")).unwrap();
    assert!(
        slots.reserve(v4("10.2.0.1")).is_none(),
        "only the other could go"
    );
    assert!(!listed.iter().chain([&other]).any(evicted));
    drop((listed, other));
    let counts = super::lock(&slots.counts);
    assert_eq!((counts.total, counts.listed), (0, 0));
}

#[test]
fn strangers_sharing_a_listed_peers_group_dont_keep_it_out() {
    let peers = super::super::PeerList::parse("10.0.0.0/24").unwrap();
    let slots = Slots::new(6, 4, 8).keeping(1, std::sync::Arc::new(peers));
    let _kept = slots.reserve(v4("10.0.0.1")).unwrap();
    let others: Vec<_> = ["10.0.1.1", "10.0.2.1", "10.1.0.1", "10.1.0.2", "10.1.0.3"]
        .map(|a| slots.reserve(v4(a)).unwrap())
        .into();
    let listed = slots.reserve(v4("10.0.0.9"));
    assert!(
        listed.is_some(),
        "as a stranger from an empty group would be"
    );
    let closed: Vec<bool> = others.iter().map(evicted).collect();
    assert_eq!(
        closed,
        [false, false, false, false, true],
        "10.1/16's newest"
    );
}
