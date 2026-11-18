//! Receipts for messages sent on links this node opened (spec §12,
//! decision register D61): each message's resolver, keyed by its link and
//! sequence number. The peer acknowledges a message that arrives ahead of a
//! gap and holds it, so an acknowledgement alone doesn't mean the peer's
//! application has it. A receipt is delivered once its message and every
//! earlier one on the link are acknowledged, when the peer has delivered
//! them all in order. If the link goes first, every receipt on it is
//! unconfirmed. Bounded by the links held and their windows (D24).

use std::collections::BTreeMap;

use ami_types::{Destination, ReceiptResolver};

#[derive(Debug)]
struct Waiting {
    resolver: ReceiptResolver,
    acknowledged: bool,
}

#[derive(Debug, Default)]
pub(crate) struct LinkReceipts {
    waiting: BTreeMap<(Destination, u32), Waiting>,
}

impl LinkReceipts {
    /// Waits for the acknowledgement of message `sequence` on `link`.
    pub(crate) fn expect(&mut self, link: Destination, sequence: u32, resolver: ReceiptResolver) {
        let waiting = Waiting {
            resolver,
            acknowledged: false,
        };
        self.waiting.insert((link, sequence), waiting);
    }

    /// The peer acknowledged message `sequence` on `link`. Settles, in
    /// order, the receipts whose messages and every earlier one are now
    /// acknowledged.
    pub(crate) fn acknowledged(&mut self, link: Destination, sequence: u32) {
        if let Some(waiting) = self.waiting.get_mut(&(link, sequence)) {
            waiting.acknowledged = true;
        }
        while let Some(entry) = self.waiting.first_entry_on(link)
            && entry.get().acknowledged
        {
            entry.remove().resolver.delivered();
        }
    }

    /// `link` is gone: no acknowledgement will come for what it carried.
    pub(crate) fn forget(&mut self, link: Destination) {
        self.waiting.retain(|(on, _), _| *on != link);
    }
}

/// The waiting message with the lowest sequence number on one link.
trait FirstOn {
    fn first_entry_on(
        &mut self,
        link: Destination,
    ) -> Option<std::collections::btree_map::OccupiedEntry<'_, (Destination, u32), Waiting>>;
}

impl FirstOn for BTreeMap<(Destination, u32), Waiting> {
    fn first_entry_on(
        &mut self,
        link: Destination,
    ) -> Option<std::collections::btree_map::OccupiedEntry<'_, (Destination, u32), Waiting>> {
        let key = *self.range((link, 0)..=(link, u32::MAX)).next()?.0;
        match self.entry(key) {
            std::collections::btree_map::Entry::Occupied(entry) => Some(entry),
            std::collections::btree_map::Entry::Vacant(_) => None,
        }
    }
}
