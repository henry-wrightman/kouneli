//! Sending a message again until it's acknowledged (decision register D24):
//! when each is due, how far past the oldest a retry goes (ADR 0020), and
//! when the link has failed.

use kouneli_crypto::TokenKey;
use kouneli_wire::packet_hash;

use super::{
    CONTEXT_CHANNEL, Channel, MAX_TRIES, Outstanding, Sent, WINDOW_SPAN, higher, seal_packet,
};
use crate::{LinkError, LinkId, LinkPacket};

/// Shortest and longest wait for an acknowledgement, in microseconds.
const RETRY_MIN_US: u64 = 500_000;
const RETRY_MAX_US: u64 = 60_000_000;

impl Channel {
    /// Seals again every message due. Nothing is recorded unless every one of
    /// them seals, so an error loses no retry.
    ///
    /// A retry carries the highest tag, the lowest rank, of its message and
    /// every message sent after it, outstanding or already acknowledged: the
    /// receiver delivers in order, so they all wait for it (D60).
    pub(crate) fn poll(
        &mut self,
        key: &TokenKey,
        id: LinkId,
        rtt_us: u64,
        now_us: u64,
    ) -> Result<Vec<LinkPacket>, LinkError> {
        let mut sealed = Vec::new();
        let reach = self.retry_reach();
        for (index, outstanding) in self.outstanding.iter().enumerate() {
            if !outstanding.may_retry(reach) || now_us < outstanding.deadline(rtt_us) {
                continue;
            }
            if outstanding.tries >= MAX_TRIES {
                return Err(LinkError::Unacknowledged);
            }
            let tag = self
                .outstanding
                .iter()
                .filter(|o| o.sequence >= outstanding.sequence)
                .map(|o| o.tag)
                .reduce(higher)
                .flatten();
            let packet = seal_packet(key, id, CONTEXT_CHANNEL, &outstanding.envelope)?;
            sealed.push((index, packet.tagged(tag)));
        }
        if !sealed.is_empty() {
            self.shrink();
        }
        for (index, packet) in &sealed {
            if let Some(outstanding) = self.outstanding.get_mut(*index) {
                outstanding
                    .hashes
                    .push(Sent::new(packet_hash(&packet.packet())));
                outstanding.tries = outstanding.tries.saturating_add(1);
                outstanding.last_sent_us = now_us;
            }
        }
        Ok(sealed.into_iter().map(|(_, packet)| packet).collect())
    }

    /// When the next message is due to be sent again. One out of reach isn't:
    /// the acknowledgement that brings it into reach sets a new deadline.
    pub(crate) fn next_deadline(&self, rtt_us: u64) -> Option<u64> {
        let reach = self.retry_reach();
        self.outstanding
            .iter()
            .filter(|o| o.may_retry(reach))
            .map(|o| o.deadline(rtt_us))
            .min()
    }

    /// The sequence number a retry must be under: the window past the oldest
    /// outstanding message, which any receiver takes. A receiver that has
    /// narrowed, or has no more room for messages far ahead, refuses ones
    /// further on, and each refusal would spend one of a message's tries.
    fn retry_reach(&self) -> u32 {
        let oldest = self.outstanding.iter().map(|o| o.sequence).min();
        oldest.map_or(u32::MAX, |oldest| oldest.saturating_add(WINDOW_SPAN))
    }
}

impl Outstanding {
    /// Whether it may be sent again, or fail the link, with retries reaching
    /// up to `reach`.
    const fn may_retry(&self, reach: u32) -> bool {
        self.sequence < reach
    }

    /// When to send again (see [`retry_wait`]).
    fn deadline(&self, rtt_us: u64) -> u64 {
        self.last_sent_us
            .saturating_add(retry_wait(rtt_us, self.tries))
    }
}

/// How long to wait after the `tries`th transmission: two and a half round
/// trips, at least half a second, doubling with each try, at most a minute.
pub(crate) fn retry_wait(rtt_us: u64, tries: u8) -> u64 {
    let base = (rtt_us.saturating_mul(5) / 2).max(RETRY_MIN_US);
    let doublings = u32::from(tries.saturating_sub(1));
    base.saturating_mul(2_u64.saturating_pow(doublings))
        .min(RETRY_MAX_US)
}
