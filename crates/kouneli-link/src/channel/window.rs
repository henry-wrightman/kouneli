//! How far ahead each end of a channel goes (ADR 0020). The receiver takes
//! messages up to its accept span ahead; the sender sends up to what the
//! peer allows, or its congestion window if that is less. The congestion
//! window grows by one for each acknowledgement and halves after a retry,
//! never under [`CHANNEL_WINDOW`](super::CHANNEL_WINDOW).

use super::{Channel, SPAN_MAX, WINDOW_SPAN};

impl Channel {
    /// Takes messages up to `span` ahead, between the window and
    /// [`CHANNEL_WINDOW_MAX`](super::CHANNEL_WINDOW_MAX).
    pub(crate) fn set_accept_span(&mut self, span: usize) {
        self.accept_span = clamp_span(span);
        self.granted_span = self.granted_span.max(self.accept_span);
    }

    pub(crate) const fn accept_span(&self) -> u32 {
        self.accept_span
    }

    /// Sends up to `span` ahead, as the peer allows, between the window
    /// and [`CHANNEL_WINDOW_MAX`](super::CHANNEL_WINDOW_MAX).
    pub(crate) fn set_send_limit(&mut self, span: usize) {
        self.send_limit = clamp_span(span);
    }

    /// How far ahead of its oldest message this end may send now.
    pub(crate) fn window(&self) -> u32 {
        self.congestion.min(self.send_limit)
    }

    /// Lets messages more than the window ahead wait, or not, whatever the
    /// accept span; ones refused for it get no proof, so the sender retries.
    pub(crate) fn set_far(&mut self, far: bool) {
        self.far = far;
    }

    /// Messages waiting for an earlier one.
    pub(crate) fn early_len(&self) -> usize {
        self.early.len()
    }

    /// One more for an acknowledgement, up to what the peer allows.
    pub(super) fn grow(&mut self) {
        self.congestion = self.congestion.saturating_add(1).min(self.send_limit);
    }

    /// Half, after a retry.
    pub(super) fn shrink(&mut self) {
        self.congestion = (self.congestion / 2).max(WINDOW_SPAN);
    }
}

/// `span` as a sequence distance, between the window and the most allowed.
fn clamp_span(span: usize) -> u32 {
    u32::try_from(span)
        .unwrap_or(SPAN_MAX)
        .clamp(WINDOW_SPAN, SPAN_MAX)
}
