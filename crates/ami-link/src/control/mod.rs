//! Keepalives, closing and RTT resends on a link (decision register D25).
//!
//! Each is sealed under the link key, and each plaintext says what it is:
//! one byte for a keepalive, the link ID for a close. A packet relabelled
//! into one of these contexts therefore doesn't decrypt to the right bytes.
//! Only the initiator asks for a keepalive and only the responder answers,
//! so one reflected back to its sender is refused.

use ami_wire::Packet;

use crate::handshake::rtt_plaintext;
use crate::{Link, LinkError, LinkPacket};

/// Context byte of a keepalive (*observe*).
pub const CONTEXT_KEEPALIVE: u8 = 0xFA;

/// Context byte of a close (*observe*).
pub const CONTEXT_LINK_CLOSE: u8 = 0xFC;

/// A keepalive asking for an answer, and the answer (*observe*).
const KEEPALIVE_ASK: u8 = 0xFF;
const KEEPALIVE_ANSWER: u8 = 0xFE;

impl Link {
    /// A keepalive asking the responder to answer. Only the initiator asks.
    pub(crate) fn keepalive(&self) -> Result<LinkPacket, LinkError> {
        if !self.is_established() || !self.is_initiator() {
            return Err(LinkError::NotEstablished);
        }
        self.seal_in(CONTEXT_KEEPALIVE, &[KEEPALIVE_ASK])
    }

    /// Takes a keepalive. The responder returns its answer; the initiator
    /// accepts only an answer, and returns nothing.
    pub(crate) fn take_keepalive(
        &self,
        packet: &Packet<'_>,
    ) -> Result<Option<LinkPacket>, LinkError> {
        if !self.is_established() {
            return Err(LinkError::NotEstablished);
        }
        if !self.is_data_for_link(packet, CONTEXT_KEEPALIVE) {
            return Err(LinkError::Malformed);
        }
        let plaintext = self.decrypt(packet.payload)?;
        let expected = if self.is_initiator() {
            KEEPALIVE_ANSWER
        } else {
            KEEPALIVE_ASK
        };
        if plaintext != [expected] {
            return Err(LinkError::Malformed);
        }
        if self.is_initiator() {
            return Ok(None);
        }
        self.seal_in(CONTEXT_KEEPALIVE, &[KEEPALIVE_ANSWER])
            .map(Some)
    }

    /// A close for this link: its ID, sealed.
    pub(crate) fn close_packet(&self) -> Result<LinkPacket, LinkError> {
        self.seal_in(CONTEXT_LINK_CLOSE, self.id().as_bytes())
    }

    /// Checks that `packet` is a close for this link: it must decrypt to
    /// the link's own ID.
    pub(crate) fn check_close(&self, packet: &Packet<'_>) -> Result<(), LinkError> {
        if !self.is_data_for_link(packet, CONTEXT_LINK_CLOSE) {
            return Err(LinkError::Malformed);
        }
        let plaintext = self.decrypt(packet.payload)?;
        if plaintext != self.id().as_bytes() {
            return Err(LinkError::Malformed);
        }
        Ok(())
    }

    /// The RTT packet sealed again with a fresh IV, so a relay that saw the
    /// lost copy doesn't drop this one as a duplicate.
    pub(crate) fn reseal_rtt(&mut self) -> Result<LinkPacket, LinkError> {
        let rtt_us = self.rtt_us().ok_or(LinkError::NotEstablished)?;
        if !self.is_initiator() {
            return Err(LinkError::NotEstablished);
        }
        self.seal_rtt(&rtt_plaintext(rtt_us))
    }
}

#[cfg(test)]
mod tests;
