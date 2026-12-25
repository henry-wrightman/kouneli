//! One second of a budget shared between flows by claims (D59): an
//! interface's between its links, and the node's between its interfaces
//! (ADR 0020).

use std::collections::BTreeMap;

/// Packets a second each flow may take from the reserve.
pub(super) const FROM_RESERVE: u32 = 2;

/// A flow's claim this second, and the packets it has been served and has
/// asked for.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Use {
    pub(super) claim: u32,
    pub(super) served: u32,
    pub(super) asked: u32,
}

/// The current second of a budget of `budget` packets.
#[derive(Debug)]
pub(super) struct Window<K> {
    pub(super) budget: u32,
    pub(super) second: u64,
    pub(super) total: u32,
    /// Claims not yet served, over every flow.
    pub(super) pending: u32,
    pub(super) flows: BTreeMap<K, Use>,
}

impl<K: Ord + Copy> Window<K> {
    pub(super) const fn new(budget: u32) -> Self {
        Self {
            budget,
            second: 0,
            total: 0,
            pending: 0,
            flows: BTreeMap::new(),
        }
    }

    /// Packets of each second kept for flows' first packets: a tenth.
    pub(super) const fn reserve(&self) -> u32 {
        self.budget / 10
    }

    /// Moves to `second`: flows that asked last second claim their share of
    /// this one, and the others go. After a gap, nothing is claimed.
    pub(super) fn roll(&mut self, second: u64) {
        if self.second == second {
            return;
        }
        let consecutive = second.saturating_sub(self.second) == 1;
        self.second = second;
        self.total = 0;
        self.flows.retain(|_, flow| consecutive && flow.asked > 0);
        let flows = u32::try_from(self.flows.len()).unwrap_or(u32::MAX);
        let share = self
            .budget
            .saturating_sub(self.reserve())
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
    pub(super) fn allow(&mut self, flow: K) -> bool {
        let (budget, reserve) = (self.budget, self.reserve());
        let entry = self.flows.entry(flow).or_default();
        entry.asked = entry.asked.saturating_add(1);
        if self.total >= budget {
            return false;
        }
        let unclaimed = self.total.saturating_add(self.pending);
        let room = if entry.served < entry.claim {
            self.pending = self.pending.saturating_sub(1);
            true
        } else if entry.served < FROM_RESERVE {
            unclaimed < budget
        } else {
            unclaimed.saturating_add(reserve) < budget
        };
        if !room {
            return false;
        }
        entry.served = entry.served.saturating_add(1);
        self.total = self.total.saturating_add(1);
        true
    }

    /// Gives back a packet [`Window::allow`] served `flow`, for one a wider
    /// budget then refused.
    pub(super) fn refund(&mut self, flow: K) {
        let Some(entry) = self.flows.get_mut(&flow) else {
            return;
        };
        entry.served = entry.served.saturating_sub(1);
        self.total = self.total.saturating_sub(1);
        if entry.served < entry.claim {
            self.pending = self.pending.saturating_add(1);
        }
    }
}
