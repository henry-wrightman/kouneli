//! How far ahead each end of a link goes (ADR 0020), and what waits behind
//! a gap.

use super::Link;
use crate::channel::Channel;

impl Link {
    /// How far ahead of its oldest unacknowledged message this end may
    /// send now (ADR 0020).
    #[must_use]
    pub fn window(&self) -> usize {
        usize::try_from(self.channel.window()).unwrap_or(crate::CHANNEL_WINDOW)
    }

    /// How far ahead of the next expected message this end takes one.
    #[must_use]
    pub fn accept_span(&self) -> usize {
        usize::try_from(self.channel.accept_span()).unwrap_or(crate::CHANNEL_WINDOW)
    }

    /// The channel, for the table to set how far ahead each end goes.
    pub(crate) const fn channel_mut(&mut self) -> &mut Channel {
        &mut self.channel
    }

    /// Messages that arrived ahead of one still missing, waiting for it.
    #[must_use]
    pub fn early_len(&self) -> usize {
        self.channel.early_len()
    }

    /// When the link closes for holding messages behind a gap too long (see
    /// [`crate::GAP_MAX_US`]).
    pub(crate) fn gap_deadline(&self) -> Option<u64> {
        self.channel.gap_deadline()
    }
}
