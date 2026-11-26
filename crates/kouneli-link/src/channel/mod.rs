//! Numbered, acknowledged messages on a link (spec §10, decision register
//! D24): the send window, retransmission and in-order delivery.
//!
//! Sequence numbers start at zero and never wrap, so a number is never
//! reused on a link. Every collection here is bounded by the window.

use std::collections::BTreeMap;

use kouneli_crypto::{Ed25519Public, SHA256_LEN, Token, TokenKey};
use kouneli_types::limits::{CHANNEL_MDU, LINK_MDU};
use kouneli_wire::{DestinationType, PacketType, packet_hash};

use crate::envelope::{INITIATOR_MESSAGE_TYPE, RESPONDER_MESSAGE_TYPE};
use crate::{DeliveryProof, Envelope, LinkError, LinkId, LinkPacket};

/// Context byte of a numbered message (*observe*).
pub const CONTEXT_CHANNEL: u8 = 0x0E;

/// Messages outstanding at once in each direction (*provisional*).
pub const CHANNEL_WINDOW: usize = 8;

/// Transmissions of one message before the link counts as failed
/// (*provisional*).
pub const MAX_TRIES: u8 = 5;

/// Shortest and longest wait for an acknowledgement, in microseconds.
const RETRY_MIN_US: u64 = 500_000;
const RETRY_MAX_US: u64 = 60_000_000;

/// The window as a sequence distance.
const WINDOW_SPAN: u32 = 8;
const _: () = assert!(CHANNEL_WINDOW == 8 && WINDOW_SPAN == 8);

/// Which end of the link this is, which fixes the message type it sends and
/// the one it accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Initiator,
    Responder,
}

impl Role {
    const fn sends(self) -> u16 {
        match self {
            Self::Initiator => INITIATOR_MESSAGE_TYPE,
            Self::Responder => RESPONDER_MESSAGE_TYPE,
        }
    }

    const fn accepts(self) -> u16 {
        match self {
            Self::Initiator => RESPONDER_MESSAGE_TYPE,
            Self::Responder => INITIATOR_MESSAGE_TYPE,
        }
    }
}

/// One end's message state.
#[derive(Debug)]
pub(crate) struct Channel {
    role: Role,
    /// The next sequence number to send; past `u16::MAX` the link is spent.
    next_send: u32,
    outstanding: Vec<Outstanding>,
    /// The next sequence number to deliver.
    next_receive: u32,
    /// Messages that arrived ahead of `next_receive`, within the window.
    early: BTreeMap<u32, Vec<u8>>,
}

#[derive(Debug)]
struct Outstanding {
    sequence: u32,
    envelope: Vec<u8>,
    /// The hash of every transmission, at most [`MAX_TRIES`].
    hashes: Vec<[u8; SHA256_LEN]>,
    first_sent_us: u64,
    last_sent_us: u64,
    tries: u8,
    /// The highest tag of this message and of every later one acknowledged
    /// while this one was outstanding, which the receiver may be holding
    /// for it (D60).
    tag: Option<u8>,
}

impl Channel {
    pub(crate) const fn role(&self) -> Role {
        self.role
    }

    pub(crate) const fn new(role: Role) -> Self {
        Self {
            role,
            next_send: 0,
            outstanding: Vec::new(),
            next_receive: 0,
            early: BTreeMap::new(),
        }
    }

    pub(crate) fn send(
        &mut self,
        key: &TokenKey,
        id: LinkId,
        message: &[u8],
        tag: Option<u8>,
        now_us: u64,
    ) -> Result<LinkPacket, LinkError> {
        if message.len() > CHANNEL_MDU {
            return Err(LinkError::TooLarge { max: CHANNEL_MDU });
        }
        // The window spans sequence numbers from the oldest unacknowledged
        // message, as the receiver's does, not a count of messages.
        let oldest = self.outstanding.iter().map(|o| o.sequence).min();
        if self.next_send >= oldest.unwrap_or(self.next_send).saturating_add(WINDOW_SPAN) {
            return Err(LinkError::WindowFull);
        }
        let sequence = u16::try_from(self.next_send).map_err(|_| LinkError::Exhausted)?;
        let envelope = Envelope {
            message_type: self.role.sends(),
            sequence,
            message,
        }
        .encode()?;
        let packet = seal_packet(key, id, CONTEXT_CHANNEL, &envelope)?.tagged(tag);
        self.outstanding.push(Outstanding {
            sequence: self.next_send,
            envelope,
            hashes: vec![packet_hash(&packet.packet())],
            first_sent_us: now_us,
            last_sent_us: now_us,
            tries: 1,
            tag,
        });
        self.next_send = self.next_send.saturating_add(1);
        Ok(packet)
    }

    /// Takes a decrypted envelope and returns the messages now deliverable
    /// in order, empty for one that arrived early, or `None` for a
    /// duplicate.
    ///
    /// A duplicate within a window of the next expected number is accepted,
    /// to be proved again in case its acknowledgement was lost. One further
    /// back is refused: the sender's window can't reach it, so it can only
    /// be a replay.
    pub(crate) fn receive(&mut self, plaintext: &[u8]) -> Result<Option<Vec<Vec<u8>>>, LinkError> {
        let envelope = Envelope::parse(plaintext)?;
        if envelope.message_type != self.role.accepts() {
            return Err(LinkError::Malformed);
        }
        let sequence = u32::from(envelope.sequence);
        if sequence < self.next_receive {
            if sequence.saturating_add(WINDOW_SPAN) < self.next_receive {
                return Err(LinkError::Malformed);
            }
            return Ok(None);
        }
        if sequence >= self.next_receive.saturating_add(WINDOW_SPAN) {
            return Err(LinkError::Malformed);
        }
        if self.early.contains_key(&sequence) {
            return Ok(None);
        }
        self.early.insert(sequence, envelope.message.to_vec());
        let mut delivered = Vec::new();
        while let Some(message) = self.early.remove(&self.next_receive) {
            delivered.push(message);
            self.next_receive = self.next_receive.saturating_add(1);
        }
        Ok(Some(delivered))
    }

    /// Whether a message sent as a packet with this hash is still awaiting
    /// its acknowledgement.
    pub(crate) fn awaits(&self, hash: &[u8; SHA256_LEN]) -> bool {
        self.outstanding.iter().any(|o| o.hashes.contains(hash))
    }

    /// Clears the message `proof` acknowledges, once the peer's signature
    /// checks. Returns its sequence number, and a round-trip sample if it
    /// was sent only once.
    pub(crate) fn acknowledge(
        &mut self,
        proof: &DeliveryProof,
        peer: &Ed25519Public,
        now_us: u64,
    ) -> Result<(u32, Option<u64>), LinkError> {
        let hash = proof.packet_hash();
        let index = self
            .outstanding
            .iter()
            .position(|o| o.hashes.contains(&hash))
            .ok_or(LinkError::Malformed)?;
        proof.verify_key(peer, &hash)?;
        let acked = self.outstanding.swap_remove(index);
        // The receiver may hold it until the earlier ones arrive, so their
        // retries take its class (D60).
        for earlier in &mut self.outstanding {
            if earlier.sequence < acked.sequence {
                earlier.tag = higher(earlier.tag, acked.tag);
            }
        }
        let sample = (acked.tries == 1).then(|| now_us.saturating_sub(acked.first_sent_us));
        Ok((acked.sequence, sample))
    }

    /// Seals again every message whose wait has passed. Nothing is recorded
    /// unless every one of them seals, so an error loses no retry.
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
        for (index, outstanding) in self.outstanding.iter().enumerate() {
            if now_us < outstanding.deadline(rtt_us) {
                continue;
            }
            if outstanding.tries >= MAX_TRIES {
                return Err(LinkError::Unacknowledged);
            }
            let tag = self
                .outstanding
                .iter()
                .filter(|later| later.sequence > outstanding.sequence)
                .fold(outstanding.tag, |tag, later| higher(tag, later.tag));
            let packet = seal_packet(key, id, CONTEXT_CHANNEL, &outstanding.envelope)?;
            sealed.push((index, packet.tagged(tag)));
        }
        for (index, packet) in &sealed {
            if let Some(outstanding) = self.outstanding.get_mut(*index) {
                outstanding.hashes.push(packet_hash(&packet.packet()));
                outstanding.tries = outstanding.tries.saturating_add(1);
                outstanding.last_sent_us = now_us;
            }
        }
        Ok(sealed.into_iter().map(|(_, packet)| packet).collect())
    }

    /// The sequence number the next message will take.
    pub(crate) const fn next_sequence(&self) -> u32 {
        self.next_send
    }

    pub(crate) fn next_deadline(&self, rtt_us: u64) -> Option<u64> {
        self.outstanding.iter().map(|o| o.deadline(rtt_us)).min()
    }

    pub(crate) fn outstanding(&self) -> usize {
        self.outstanding.len()
    }
}

impl Outstanding {
    /// When to send again (see [`retry_wait`]).
    fn deadline(&self, rtt_us: u64) -> u64 {
        self.last_sent_us
            .saturating_add(retry_wait(rtt_us, self.tries))
    }
}

/// The higher of two tags: the lower rank, or untagged, which a node keeps
/// in its highest class (D60).
const fn higher(a: Option<u8>, b: Option<u8>) -> Option<u8> {
    match (a, b) {
        (Some(a), Some(b)) if a <= b => Some(a),
        (Some(_), Some(b)) => Some(b),
        _ => None,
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

/// Seals `plaintext` into a data packet on link `id`.
pub(crate) fn seal_packet(
    key: &TokenKey,
    id: LinkId,
    context: u8,
    plaintext: &[u8],
) -> Result<LinkPacket, LinkError> {
    if plaintext.len() > LINK_MDU {
        return Err(LinkError::TooLarge { max: LINK_MDU });
    }
    let token = Token::encrypt(key, plaintext).map_err(LinkError::from)?;
    Ok(LinkPacket::new(
        PacketType::Data,
        DestinationType::Link,
        id.destination(),
        context,
        token.into_bytes(),
    ))
}

#[cfg(test)]
mod tests;
