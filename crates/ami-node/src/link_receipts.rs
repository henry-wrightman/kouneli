//! Receipts for messages sent on links this node opened (spec §12,
//! decision register D61): each message's resolver, keyed by its link and
//! sequence number, until the peer acknowledges it, when its receipt is
//! delivered, or the link goes, when every receipt on it is unconfirmed.
//! Bounded by the links held and their windows (D24): a message stays only
//! while it is outstanding on an open link.

use std::collections::BTreeMap;

use ami_types::{Destination, ReceiptResolver};

#[derive(Debug, Default)]
pub(crate) struct LinkReceipts {
    waiting: BTreeMap<(Destination, u32), ReceiptResolver>,
}

impl LinkReceipts {
    /// Waits for the acknowledgement of message `sequence` on `link`.
    pub(crate) fn expect(&mut self, link: Destination, sequence: u32, resolver: ReceiptResolver) {
        self.waiting.insert((link, sequence), resolver);
    }

    /// The peer acknowledged message `sequence` on `link`.
    pub(crate) fn delivered(&mut self, link: Destination, sequence: u32) {
        if let Some(resolver) = self.waiting.remove(&(link, sequence)) {
            resolver.delivered();
        }
    }

    /// `link` is gone: no acknowledgement will come for what it carried.
    pub(crate) fn forget(&mut self, link: Destination) {
        self.waiting.retain(|(on, _), _| *on != link);
    }
}
