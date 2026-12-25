use kouneli_route::Millis;
use kouneli_types::{Destination, InterfaceId};

use super::{
    FLOWS_MAX, FROM_RESERVE, Flow, INBOUND_PACKETS_PER_SECOND, INBOUND_PACKETS_PER_SECOND_FAST,
    INBOUND_PACKETS_PER_SECOND_NODE, InboundBudget, RESERVE,
};

const ON: InterfaceId = InterfaceId::new(1);

fn link(n: u8) -> Flow {
    Flow::Link(Destination::from_bytes([n; 16]))
}

/// How many of `tries` packets `flow` gets at `second`.
fn spend(budget: &mut InboundBudget, flow: Flow, second: u64, tries: u32) -> u32 {
    spend_on(budget, ON, flow, second, tries)
}

/// The same on `interface`.
fn spend_on(
    budget: &mut InboundBudget,
    interface: InterfaceId,
    flow: Flow,
    second: u64,
    tries: u32,
) -> u32 {
    let now = Millis(second.checked_mul(1_000).unwrap());
    let served = (0..tries)
        .filter(|_| budget.allow(interface, flow, now))
        .count();
    u32::try_from(served).unwrap()
}

#[test]
fn a_flow_alone_takes_all_but_the_reserve() {
    let mut budget = InboundBudget::default();
    let kept = INBOUND_PACKETS_PER_SECOND - RESERVE;
    assert_eq!(spend(&mut budget, link(1), 0, 150), kept);
    assert_eq!(spend(&mut budget, link(1), 1, 150), kept);
}

#[test]
fn prio_3_a_quiet_flow_gets_its_first_packets_beside_a_busy_one() {
    let mut budget = InboundBudget::default();
    for second in 0..4 {
        // From second 1 the vote's flow claims the one it asked for.
        let busy = if second == 0 { 90 } else { 89 };
        assert_eq!(spend(&mut budget, link(1), second, 150), busy);
        // A vote from a flow that was quiet the second before.
        assert_eq!(spend(&mut budget, Flow::Anonymous, second, 1), 1);
    }
}

#[test]
fn the_reserve_serves_each_flow_only_its_first_packets() {
    let mut budget = InboundBudget::default();
    assert_eq!(spend(&mut budget, link(1), 0, 150), 90);
    for n in 2..=6 {
        assert_eq!(spend(&mut budget, link(n), 0, 10), FROM_RESERVE);
    }
    // The reserve is spent, and the total never passes the budget.
    assert_eq!(spend(&mut budget, link(7), 0, 10), 0);
    assert_eq!(spend(&mut budget, Flow::Anonymous, 0, 1), 0);
}

#[test]
fn the_reserve_never_takes_a_packet_already_claimed() {
    let mut budget = InboundBudget::default();
    // Link 1 claims 90 of the next second, and before it uses them six
    // new flows ask: the reserve serves ten of their packets, no more.
    assert_eq!(spend(&mut budget, link(1), 0, 150), 90);
    let first: u32 = (2..=7).map(|n| spend(&mut budget, link(n), 1, 2)).sum();
    assert_eq!(first, RESERVE);
    assert_eq!(spend(&mut budget, link(1), 1, 150), 90);
}

#[test]
fn a_refused_flow_claims_more_each_second_up_to_its_share() {
    let mut budget = InboundBudget::default();
    assert_eq!(spend(&mut budget, link(1), 0, 150), 90);
    assert_eq!(spend(&mut budget, link(2), 0, 5), 2);
    // The flood comes first each second, but link 2 keeps what it asked
    // for the second before, up to half of the 90 not in reserve.
    assert_eq!(spend(&mut budget, link(1), 1, 150), 85);
    assert_eq!(spend(&mut budget, link(2), 1, 60), 5);
    assert_eq!(spend(&mut budget, link(1), 2, 150), 45);
    assert_eq!(spend(&mut budget, link(2), 2, 60), 45);
}

#[test]
fn past_its_share_a_flow_takes_only_what_others_have_not_claimed() {
    let mut budget = InboundBudget::default();
    for (flow, tries) in [
        (Flow::Anonymous, 10),
        (Flow::Forwarded, 10),
        (link(1), 200),
        (link(2), 200),
    ] {
        spend(&mut budget, flow, 0, tries);
    }
    // Four flows: shares of 22 of the 90. The two small ones claim 10
    // each and use them; link 2 claims its 22, so link 1 gets 22 + 26,
    // and the reserve's 10 stay unspent.
    assert_eq!(spend(&mut budget, Flow::Anonymous, 1, 10), 10);
    assert_eq!(spend(&mut budget, Flow::Forwarded, 1, 10), 10);
    assert_eq!(spend(&mut budget, link(1), 1, 200), 48);
    assert_eq!(spend(&mut budget, link(2), 1, 200), 22);
    assert_eq!(spend(&mut budget, Flow::Anonymous, 1, 10), 0);
}

#[test]
fn a_flow_claims_only_what_it_asked_for_and_only_the_second_after() {
    let mut budget = InboundBudget::default();
    assert_eq!(spend(&mut budget, link(2), 0, 1), 1);
    assert_eq!(spend(&mut budget, link(1), 1, 150), 89);
    assert_eq!(spend(&mut budget, link(1), 2, 150), 90);
    // Link 2 asked for nothing in second 1, so it claims nothing in
    // second 2, and gets only the reserve's first packets.
    assert_eq!(spend(&mut budget, link(2), 2, 5), FROM_RESERVE);
    // A gap of a second or more starts every claim afresh.
    assert_eq!(spend(&mut budget, link(1), 4, 150), 90);
}

#[test]
fn a_flow_that_asked_for_nothing_for_a_second_leaves_the_divisor() {
    let mut budget = InboundBudget::default();
    for n in 1..=3 {
        spend(&mut budget, link(n), 0, 200);
    }
    spend(&mut budget, link(1), 1, 200);
    spend(&mut budget, link(2), 1, 200);
    // Link 3 asked for nothing in second 1, so two flows share second 2:
    // link 1 gets its half of the 90, and link 2 claims the rest.
    assert_eq!(spend(&mut budget, link(1), 2, 200), 45);
    assert_eq!(spend(&mut budget, link(2), 2, 200), 45);
}

#[test]
fn past_the_flow_limit_new_links_share_the_anonymous_flow() {
    let mut budget = InboundBudget::default();
    let now = Millis(0);
    for n in 0..FLOWS_MAX + 10 {
        let bytes = u32::try_from(n).unwrap().to_le_bytes();
        let mut id = [0_u8; 16];
        id[..4].copy_from_slice(&bytes);
        budget.allow(ON, Flow::Link(Destination::from_bytes(id)), now);
    }
    let window = &budget.windows[&ON];
    assert_eq!(window.flows.len(), FLOWS_MAX + 1);
    assert!(window.flows.contains_key(&Flow::Anonymous));
}

#[test]
fn flows_that_appear_during_a_second_cannot_take_a_claim() {
    let mut budget = InboundBudget::default();
    spend(&mut budget, link(1), 0, 150);
    spend(&mut budget, link(9), 0, 60);
    // Link 9 claims half of second 1's 90. Link 1 takes its half, and
    // new links get the reserve's first packets but nothing that link
    // 9 has claimed.
    assert_eq!(spend(&mut budget, link(1), 1, 150), 45);
    for n in 2..=4 {
        assert_eq!(spend(&mut budget, link(n), 1, 100), FROM_RESERVE);
    }
    assert_eq!(spend(&mut budget, link(9), 1, 60), 45);
}

#[test]
fn with_more_flows_than_packets_each_still_claims_one() {
    let mut budget = InboundBudget::default();
    for n in 0..150 {
        spend(&mut budget, link(n), 0, 1);
    }
    spend(&mut budget, link(200), 0, 5);
    // A flood on one link takes its own claim and none of the others'.
    assert_eq!(spend(&mut budget, link(0), 1, 150), 1);
    assert_eq!(spend(&mut budget, link(200), 1, 5), 1);
}

#[test]
fn interfaces_have_their_own_budgets_and_forgetting_one_starts_afresh() {
    let mut budget = InboundBudget::default();
    let other = InterfaceId::new(2);
    assert_eq!(spend(&mut budget, link(1), 0, 150), 90);
    assert!(budget.allow(other, link(1), Millis(0)));
    budget.forget(ON);
    assert_eq!(spend(&mut budget, link(1), 0, 150), 90);
}

#[test]
fn a_fast_interface_has_ten_times_the_budget_and_a_slow_one_keeps_it() {
    let mut budget = InboundBudget::default();
    let fast = InterfaceId::new(2);
    budget.set_fast(fast, true);
    let kept = INBOUND_PACKETS_PER_SECOND_FAST - INBOUND_PACKETS_PER_SECOND_FAST / 10;
    assert_eq!(kept, 900);
    assert_eq!(spend_on(&mut budget, fast, link(1), 0, 2_000), kept);
    assert_eq!(spend(&mut budget, link(1), 0, 2_000), 90);
    // Marked slow again, it is back to the slow budget.
    budget.set_fast(fast, false);
    assert_eq!(spend_on(&mut budget, fast, link(1), 1, 2_000), 90);
}

#[test]
fn the_node_shares_its_budget_between_fast_interfaces() {
    let mut budget = InboundBudget::default();
    let interfaces: Vec<InterfaceId> = (2..=7).map(InterfaceId::new).collect();
    for &interface in &interfaces {
        budget.set_fast(interface, true);
    }
    for second in 0..3 {
        let got: Vec<u32> = interfaces
            .iter()
            .map(|&interface| spend_on(&mut budget, interface, link(1), second, 2_000))
            .collect();
        assert!(
            got.iter().sum::<u32>() <= INBOUND_PACKETS_PER_SECOND_NODE,
            "{got:?}"
        );
        if second > 0 {
            // Each claims a sixth of the 3,600 not in the node's reserve.
            assert!(got.iter().all(|&n| n >= 600), "{got:?}");
        }
    }
}

#[test]
fn a_packet_the_node_refuses_costs_its_interface_nothing() {
    let mut budget = InboundBudget::default();
    for n in 2..=6 {
        let interface = InterfaceId::new(n);
        budget.set_fast(interface, true);
        spend_on(&mut budget, interface, link(1), 0, 2_000);
    }
    // Past the node's own reserve, a new interface gets only its first
    // packets from it, and its window counts only those as spent.
    let last = InterfaceId::new(7);
    budget.set_fast(last, true);
    let node_kept = INBOUND_PACKETS_PER_SECOND_NODE - INBOUND_PACKETS_PER_SECOND_NODE / 10;
    assert!(budget.node.total >= node_kept);
    assert_eq!(spend_on(&mut budget, last, link(1), 0, 50), FROM_RESERVE);
    assert_eq!(budget.windows[&last].total, FROM_RESERVE);
}

#[test]
fn a_slow_interface_keeps_its_budget_when_fast_ones_spend_the_nodes() {
    let mut budget = InboundBudget::default();
    for n in 2..=6 {
        let interface = InterfaceId::new(n);
        budget.set_fast(interface, true);
        spend_on(&mut budget, interface, link(1), 0, 2_000);
    }
    let slow = InterfaceId::new(9);
    budget.set_fast(slow, false);
    let all_but_reserve = INBOUND_PACKETS_PER_SECOND - RESERVE;
    assert_eq!(
        spend_on(&mut budget, slow, link(1), 0, 200),
        all_but_reserve
    );
}

/// A refund puts back what the packet took: from the flow's claim, which
/// stays kept for it, or from capacity past the claim, which doesn't.
#[test]
fn a_refund_gives_back_the_claim_only_if_it_came_from_it() {
    let mut window = super::window::Window::<u8>::new(INBOUND_PACKETS_PER_SECOND);
    for _ in 0..2 {
        window.allow(1);
    }
    window.roll(1);
    assert_eq!(window.pending, 2);
    assert!(window.allow(1));
    window.refund(1);
    assert_eq!((window.pending, window.total), (2, 0), "within the claim");
    for _ in 0..3 {
        assert!(window.allow(1));
    }
    assert_eq!(window.pending, 0);
    window.refund(1);
    assert_eq!((window.pending, window.total), (0, 2), "past the claim");
}
