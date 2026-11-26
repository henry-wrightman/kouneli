//! Keepalives and closing on a link (decision register D25).
//!
//! Each is sealed under the link key, and each plaintext says what it is: a
//! marker byte and a counter for a keepalive, the link ID for a close. A
//! packet relabelled into one of these contexts decrypts, since the MAC
//! doesn't cover the context byte, but not to the right bytes.
//!
//! Only the initiator asks for a keepalive and only the responder answers,
//! so one reflected back to its sender is refused. Each ask carries a
//! counter: the responder accepts only a higher one than it has seen, and
//! the initiator accepts only an answer to an ask not yet answered, so a
//! replayed keepalive can't hold a dead link open.

use kouneli_wire::Packet;

use crate::{Link, LinkError, LinkPacket};

/// Context byte of a keepalive (*observe*).
pub const CONTEXT_KEEPALIVE: u8 = 0xFA;

/// Context byte of a close (*observe*).
pub const CONTEXT_LINK_CLOSE: u8 = 0xFC;

/// A keepalive asking for an answer, and the answer (*observe*).
const KEEPALIVE_ASK: u8 = 0xFF;
const KEEPALIVE_ANSWER: u8 = 0xFE;

/// A keepalive's plaintext: the marker byte, then a big-endian counter.
const KEEPALIVE_LEN: usize = 5;

/// Keepalive counters. The initiator counts asks sent and the highest
/// answered; the responder keeps the highest ask it has answered.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Keepalives {
    asked: u32,
    answered: u32,
}

impl Keepalives {
    pub(crate) const NONE: Self = Self {
        asked: 0,
        answered: 0,
    };
}

impl Link {
    /// A keepalive asking the responder to answer, with the next counter.
    /// Only the initiator asks.
    pub(crate) fn keepalive(&mut self) -> Result<LinkPacket, LinkError> {
        if !self.is_established() || !self.is_initiator() {
            return Err(LinkError::NotEstablished);
        }
        let counter = self.keepalives.asked.saturating_add(1);
        self.keepalives.asked = counter;
        self.seal_in(CONTEXT_KEEPALIVE, &keepalive(KEEPALIVE_ASK, counter))
    }

    /// Takes a keepalive. The responder answers a new ask; the initiator
    /// takes an answer to an ask not yet answered, and returns nothing.
    pub(crate) fn take_keepalive(
        &mut self,
        packet: &Packet<'_>,
    ) -> Result<Option<LinkPacket>, LinkError> {
        if !self.is_established() {
            return Err(LinkError::NotEstablished);
        }
        if !self.is_data_for_link(packet, CONTEXT_KEEPALIVE) {
            return Err(LinkError::Malformed);
        }
        let plaintext = self.decrypt(packet.payload)?;
        let (marker, counter) = parse_keepalive(&plaintext)?;
        let counts = self.keepalives;
        if self.is_initiator() {
            let fresh = counter > counts.answered && counter <= counts.asked;
            if marker != KEEPALIVE_ANSWER || !fresh {
                return Err(LinkError::Malformed);
            }
            self.keepalives.answered = counter;
            return Ok(None);
        }
        if marker != KEEPALIVE_ASK || counter <= counts.answered {
            return Err(LinkError::Malformed);
        }
        self.keepalives.answered = counter;
        let answer = keepalive(KEEPALIVE_ANSWER, counter);
        self.seal_in(CONTEXT_KEEPALIVE, &answer).map(Some)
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
}

fn keepalive(marker: u8, counter: u32) -> [u8; KEEPALIVE_LEN] {
    let [a, b, c, d] = counter.to_be_bytes();
    [marker, a, b, c, d]
}

fn parse_keepalive(plaintext: &[u8]) -> Result<(u8, u32), LinkError> {
    let [marker, a, b, c, d]: [u8; KEEPALIVE_LEN] =
        plaintext.try_into().map_err(|_| LinkError::Malformed)?;
    Ok((marker, u32::from_be_bytes([a, b, c, d])))
}

#[cfg(test)]
mod tests;
