//! A per-interface budget for inbound packets other than announces
//! (decision register D9, D30). It is checked before any decryption, so one
//! peer can't spend the node's CPU or crowd out other classes for free.

use std::collections::BTreeMap;

use ami_route::Millis;
use ami_types::InterfaceId;

/// Packets each interface may deliver for opening in one second
/// (*provisional*).
pub const INBOUND_PACKETS_PER_SECOND: u32 = 100;

/// One counter per open interface, for the current second.
#[derive(Debug, Default)]
pub(crate) struct InboundBudget {
    windows: BTreeMap<InterfaceId, (u64, u32)>,
}

impl InboundBudget {
    /// Spends one packet of `interface`'s budget, if any is left this second.
    pub(crate) fn allow(&mut self, interface: InterfaceId, now: Millis) -> bool {
        let second = now.0 / 1_000;
        let (window, count) = self.windows.entry(interface).or_insert((second, 0));
        if *window != second {
            *window = second;
            *count = 0;
        }
        if *count >= INBOUND_PACKETS_PER_SECOND {
            return false;
        }
        *count = count.saturating_add(1);
        true
    }

    pub(crate) fn forget(&mut self, interface: InterfaceId) {
        self.windows.remove(&interface);
    }
}
