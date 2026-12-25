//! How far ahead each end of a link may send (ADR 0020): the receiver
//! widens what it takes while the link carries a transfer, and tells the
//! sender, which grows towards that as acknowledgements come.

use super::{Entry, LinkTable};
use crate::LinkId;

/// Messages more than [`crate::CHANNEL_WINDOW`] ahead wait on a link only
/// while the table holds fewer than this many waiting for an earlier one,
/// over every link: about 3.3 MiB (*provisional*, ADR 0020).
pub const EARLY_AHEAD_MAX: usize = 8_192;

impl LinkTable {
    /// Removes link `id`, and its waiting messages from the count.
    pub(super) fn forget(&mut self, id: LinkId) -> Option<Entry> {
        let entry = self.entries.remove(&id)?;
        if let Entry::Open(open) = &entry {
            self.early = self.early.saturating_sub(open.link.early_len());
        }
        Some(entry)
    }

    /// Messages waiting for an earlier one, over every link.
    #[must_use]
    pub const fn early(&self) -> usize {
        self.early
    }

    /// Takes messages on link `id` up to `span` ahead, between
    /// [`crate::CHANNEL_WINDOW`] and [`crate::CHANNEL_WINDOW_MAX`]. False
    /// for a link that isn't open.
    pub fn set_accept_span(&mut self, id: LinkId, span: usize) -> bool {
        match self.entries.get_mut(&id) {
            Some(Entry::Open(open)) => {
                open.link.channel_mut().set_accept_span(span);
                true
            }
            _ => false,
        }
    }

    /// Sends on link `id` up to `span` ahead, as its peer allows, between
    /// [`crate::CHANNEL_WINDOW`] and [`crate::CHANNEL_WINDOW_MAX`]. False
    /// for a link that isn't open.
    pub fn set_send_limit(&mut self, id: LinkId, span: usize) -> bool {
        match self.entries.get_mut(&id) {
            Some(Entry::Open(open)) => {
                open.link.channel_mut().set_send_limit(span);
                true
            }
            _ => false,
        }
    }
}
