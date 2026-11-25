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
//! asked for, refused packets included, up to a fair share: the budget over
//! those flows, and at least one. A flow is served from its claim, or else
//! only while the claims the others haven't used yet still fit.

use std::collections::BTreeMap;

use kouneli_route::Millis;
use kouneli_types::{Destination, InterfaceId};

/// Packets each interface may deliver for opening in one second
/// (*provisional*).
pub const INBOUND_PACKETS_PER_SECOND: u32 = 100;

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

    /// Spends one packet for `flow` from its claim, or from capacity no
    /// flow has claimed.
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
        if entry.served < entry.claim {
            self.pending = self.pending.saturating_sub(1);
        } else if self.total.saturating_add(self.pending) >= INBOUND_PACKETS_PER_SECOND {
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

    use super::{FLOWS_MAX, Flow, INBOUND_PACKETS_PER_SECOND, InboundBudget};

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
    fn a_flow_alone_takes_the_whole_budget_and_no_more() {
        let mut budget = InboundBudget::default();
        assert_eq!(
            spend(&mut budget, link(1), 0, 150),
            INBOUND_PACKETS_PER_SECOND
        );
        assert_eq!(
            spend(&mut budget, link(1), 1, 150),
            INBOUND_PACKETS_PER_SECOND
        );
    }

    #[test]
    fn a_refused_flow_claims_more_each_second_up_to_its_share() {
        let mut budget = InboundBudget::default();
        assert_eq!(spend(&mut budget, link(1), 0, 150), 100);
        assert_eq!(spend(&mut budget, link(2), 0, 5), 0);
        // The flood comes first each second, but link 2 keeps what it asked
        // for the second before, up to half.
        assert_eq!(spend(&mut budget, link(1), 1, 150), 95);
        assert_eq!(spend(&mut budget, link(2), 1, 60), 5);
        assert_eq!(spend(&mut budget, link(1), 2, 150), 50);
        assert_eq!(spend(&mut budget, link(2), 2, 60), 50);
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
        // Four flows: shares of 25. The two small ones claim 10 each and
        // use them; link 2 claims its 25, so link 1 gets 25 + 30.
        assert_eq!(spend(&mut budget, Flow::Anonymous, 1, 10), 10);
        assert_eq!(spend(&mut budget, Flow::Forwarded, 1, 10), 10);
        assert_eq!(spend(&mut budget, link(1), 1, 200), 55);
        assert_eq!(spend(&mut budget, link(2), 1, 200), 25);
        assert_eq!(spend(&mut budget, Flow::Anonymous, 1, 10), 0);
    }

    #[test]
    fn a_flow_claims_only_what_it_asked_for_and_only_the_second_after() {
        let mut budget = InboundBudget::default();
        assert_eq!(spend(&mut budget, link(2), 0, 1), 1);
        assert_eq!(spend(&mut budget, link(1), 1, 150), 99);
        assert_eq!(spend(&mut budget, link(1), 2, 150), 100);
        // A gap of a second or more starts every claim afresh.
        assert_eq!(spend(&mut budget, link(2), 2, 1), 0);
        assert_eq!(spend(&mut budget, link(1), 4, 150), 100);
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
        // link 1 gets its half, and link 2 claims the rest.
        assert_eq!(spend(&mut budget, link(1), 2, 200), 50);
        assert_eq!(spend(&mut budget, link(2), 2, 200), 50);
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
        // Link 9 claims half of second 1. Link 1 takes its half, and new
        // links get nothing that link 9 has claimed.
        assert_eq!(spend(&mut budget, link(1), 1, 150), 50);
        for n in 2..=4 {
            assert_eq!(spend(&mut budget, link(n), 1, 100), 0);
        }
        assert_eq!(spend(&mut budget, link(9), 1, 60), 50);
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
        assert_eq!(spend(&mut budget, link(1), 0, 150), 100);
        assert!(budget.allow(other, link(1), Millis(0)));
        budget.forget(ON);
        assert_eq!(spend(&mut budget, link(1), 0, 150), 100);
    }
}
