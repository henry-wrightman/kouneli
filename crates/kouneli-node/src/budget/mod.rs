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
//!
//! An interface of 1 Mbit/s or more has ten times the budget, and the node
//! has a budget of its own for those interfaces, shared between them by the
//! same claims, so many fast connections can't take more than it (ADR
//! 0020). Slower interfaces keep theirs, whatever the fast ones spend.

use std::collections::BTreeMap;

use kouneli_route::Millis;
use kouneli_types::{Destination, InterfaceId};

mod window;

#[cfg(test)]
use window::FROM_RESERVE;
use window::Window;

/// Packets each interface under 1 Mbit/s may deliver for opening in one
/// second (*provisional*).
pub const INBOUND_PACKETS_PER_SECOND: u32 = 100;

/// The same for an interface of 1 Mbit/s or more (*provisional*, ADR 0020).
pub const INBOUND_PACKETS_PER_SECOND_FAST: u32 = 1_000;

/// Packets the node as a whole may deliver for opening in one second, over
/// every interface (*provisional*, ADR 0020).
pub const INBOUND_PACKETS_PER_SECOND_NODE: u32 = 4_000;

/// A slow interface's reserve, for tests.
#[cfg(test)]
const RESERVE: u32 = INBOUND_PACKETS_PER_SECOND / 10;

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

/// Each interface's current second, and the node's.
#[derive(Debug)]
pub(crate) struct InboundBudget {
    windows: BTreeMap<InterfaceId, Window<Flow>>,
    node: Window<InterfaceId>,
}

impl Default for InboundBudget {
    fn default() -> Self {
        Self {
            windows: BTreeMap::new(),
            node: Window::new(INBOUND_PACKETS_PER_SECOND_NODE),
        }
    }
}

impl InboundBudget {
    /// Gives `interface` the fast budget, or the slow one.
    pub(crate) fn set_fast(&mut self, interface: InterfaceId, fast: bool) {
        let budget = if fast {
            INBOUND_PACKETS_PER_SECOND_FAST
        } else {
            INBOUND_PACKETS_PER_SECOND
        };
        self.windows
            .entry(interface)
            .or_insert_with(|| Window::new(budget))
            .budget = budget;
    }

    /// Spends one packet of `interface`'s budget for `flow`, and one of the
    /// node's for `interface` if it is fast, if their shares or unclaimed
    /// capacity allow this second. Spends neither otherwise.
    pub(crate) fn allow(&mut self, interface: InterfaceId, flow: Flow, now: Millis) -> bool {
        let second = now.0.checked_div(1_000).unwrap_or(0);
        let window = self
            .windows
            .entry(interface)
            .or_insert_with(|| Window::new(INBOUND_PACKETS_PER_SECOND));
        window.roll(second);
        let flow = if window.flows.contains_key(&flow) || window.flows.len() < FLOWS_MAX {
            flow
        } else {
            Flow::Anonymous
        };
        if !window.allow(flow) {
            return false;
        }
        if window.budget < INBOUND_PACKETS_PER_SECOND_FAST {
            return true;
        }
        self.node.roll(second);
        if self.node.allow(interface) {
            return true;
        }
        window.refund(flow);
        false
    }

    pub(crate) fn forget(&mut self, interface: InterfaceId) {
        self.windows.remove(&interface);
    }
}

#[cfg(test)]
mod tests;
