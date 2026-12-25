//! A per-interface budget for inbound packets other than announces
//! (decision register D9, D30, D59). It is checked before any decryption, so
//! one peer can't spend the node's CPU for free.
//!
//! The budget is shared between flows (D59): each link is a flow, and so
//! are single packets for this node (with link requests and proofs of its
//! packets), and packets forwarded for others (with the proofs passed back).
//! A packet's class is sealed inside it, but its link isn't, so a burst on
//! one link, or from anonymous senders, can't crowd out the other links on
//! the interface.
//!
//! When a second starts, each flow that asked last second claims what it
//! asked for, refused packets included, up to a fair share: the budget less
//! a reserve, over those flows, and at least one. A flow is served from its
//! claim, or else only while the claims the others haven't used yet, and the
//! reserve, still fit. The reserve, a tenth, serves a flow's first packets
//! each second, so a packet from a flow that was quiet gets through beside a
//! busy one, such as a vote beside a transfer (ADR 0020).

use std::collections::BTreeMap;

use kouneli_route::Millis;
use kouneli_types::{Destination, InterfaceId};

/// Packets each interface may deliver for opening in one second
/// (*provisional*).
pub const INBOUND_PACKETS_PER_SECOND: u32 = 100;

/// Packets of each second kept for flows' first packets: a tenth.
const RESERVE: u32 = INBOUND_PACKETS_PER_SECOND / 10;

/// Packets a second each flow may take from the reserve.
const FROM_RESERVE: u32 = 2;

/// The most flows one interface tracks: links beyond it share the
/// anonymous flow's.
const FLOWS_MAX: usize = 2_048;

/// Where an inbound packet belongs, for sharing the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Flow {
    /// Single packets for this node, link requests and proofs of its
    /// packets: anyone may send them, and nothing tells their senders apart
    /// before opening.
    Anonymous,
    /// Packets forwarded for others, and proofs passed back for them.
    Forwarded,
    /// One link, held or relayed by this node.
    Link(Destination),
}

/// A flow's claim this second, and the packets it has been served and has
/// asked for.
#[derive(Clone, Copy, Debug, Default)]
struct Use {
    claim: u32,
    served: u32,
    asked: u32,
}

/// One interface's current second.
#[derive(Debug, Default)]
struct Window {
    second: u64,
    total: u32,
    /// Claims not yet served, over every flow.
    pending: u32,
    flows: BTreeMap<Flow, Use>,
}

impl Window {
    /// Moves to `second`: flows that asked last second claim their share of
    /// this one, and the others go. After a gap, nothing is claimed.
    fn roll(&mut self, second: u64) {
        if self.second == second {
            return;
        }
        let consecutive = second.saturating_sub(self.second) == 1;
        self.second = second;
        self.total = 0;
        self.flows.retain(|_, flow| consecutive && flow.asked > 0);
        let flows = u32::try_from(self.flows.len()).unwrap_or(u32::MAX);
        let share = INBOUND_PACKETS_PER_SECOND
            .saturating_sub(RESERVE)
            .checked_div(flows)
            .unwrap_or(0)
            .max(1);
        self.pending = 0;
        for flow in self.flows.values_mut() {
            flow.claim = flow.asked.min(share);
            flow.served = 0;
            flow.asked = 0;
            self.pending = self.pending.saturating_add(flow.claim);
        }
    }

    /// Spends one packet for `flow` from its claim, from the reserve for
    /// its first packets, or from capacity nothing has claimed or kept.
    fn allow(&mut self, flow: Flow) -> bool {
        let flow = if self.flows.contains_key(&flow) || self.flows.len() < FLOWS_MAX {
            flow
        } else {
            Flow::Anonymous
        };
        let entry = self.flows.entry(flow).or_default();
        entry.asked = entry.asked.saturating_add(1);
        if self.total >= INBOUND_PACKETS_PER_SECOND {
            return false;
        }
        let unclaimed = self.total.saturating_add(self.pending);
        let room = if entry.served < entry.claim {
            self.pending = self.pending.saturating_sub(1);
            true
        } else if entry.served < FROM_RESERVE {
            unclaimed < INBOUND_PACKETS_PER_SECOND
        } else {
            unclaimed.saturating_add(RESERVE) < INBOUND_PACKETS_PER_SECOND
        };
        if !room {
            return false;
        }
        entry.served = entry.served.saturating_add(1);
        self.total = self.total.saturating_add(1);
        true
    }
}

/// One window per open interface.
#[derive(Debug, Default)]
pub(crate) struct InboundBudget {
    windows: BTreeMap<InterfaceId, Window>,
}

impl InboundBudget {
    /// Spends one packet of `interface`'s budget for `flow`, if its share
    /// or unclaimed capacity allows this second.
    pub(crate) fn allow(&mut self, interface: InterfaceId, flow: Flow, now: Millis) -> bool {
        let second = now.0.checked_div(1_000).unwrap_or(0);
        let window = self.windows.entry(interface).or_default();
        window.roll(second);
        window.allow(flow)
    }

    pub(crate) fn forget(&mut self, interface: InterfaceId) {
        self.windows.remove(&interface);
    }
}

#[cfg(test)]
mod tests {
    use kouneli_route::Millis;
    use kouneli_types::{Destination, InterfaceId};

    use super::{
        FLOWS_MAX, FROM_RESERVE, Flow, INBOUND_PACKETS_PER_SECOND, InboundBudget, RESERVE,
    };

    const ON: InterfaceId = InterfaceId::new(1);

    fn link(n: u8) -> Flow {
        Flow::Link(Destination::from_bytes([n; 16]))
    }

    /// How many of `tries` packets `flow` gets at `second`.
    fn spend(budget: &mut InboundBudget, flow: Flow, second: u64, tries: u32) -> u32 {
        let now = Millis(second.checked_mul(1_000).unwrap());
        let served = (0..tries).filter(|_| budget.allow(ON, flow, now)).count();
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
}
