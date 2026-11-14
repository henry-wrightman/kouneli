//! Numbered, acknowledged messages on a link (spec §10, decision register
//! D24): the send window, retransmission and in-order delivery.
//!
//! Sequence numbers start at zero and never wrap, so a number is never
//! reused on a link. Every collection here is bounded by the window.

use std::collections::BTreeMap;

use ami_crypto::{Ed25519Public, SHA256_LEN, Token, TokenKey};
use ami_types::limits::{CHANNEL_MDU, LINK_MDU};
use ami_wire::{DestinationType, PacketType, packet_hash};

use crate::envelope::AMI_MESSAGE_TYPE;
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

/// One end's message state.
#[derive(Debug, Default)]
pub(crate) struct Channel {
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
    envelope: Vec<u8>,
    /// The hash of every transmission, at most [`MAX_TRIES`].
    hashes: Vec<[u8; SHA256_LEN]>,
    first_sent_us: u64,
    last_sent_us: u64,
    tries: u8,
}

impl Channel {
    pub(crate) fn send(
        &mut self,
        key: &TokenKey,
        id: LinkId,
        message: &[u8],
        now_us: u64,
    ) -> Result<LinkPacket, LinkError> {
        if message.len() > CHANNEL_MDU {
            return Err(LinkError::TooLarge { max: CHANNEL_MDU });
        }
        if self.outstanding.len() >= CHANNEL_WINDOW {
            return Err(LinkError::WindowFull);
        }
        let sequence = u16::try_from(self.next_send).map_err(|_| LinkError::Exhausted)?;
        let envelope = Envelope {
            message_type: AMI_MESSAGE_TYPE,
            sequence,
            message,
        }
        .encode()?;
        let packet = seal_packet(key, id, CONTEXT_CHANNEL, &envelope)?;
        self.outstanding.push(Outstanding {
            envelope,
            hashes: vec![packet_hash(&packet.packet())],
            first_sent_us: now_us,
            last_sent_us: now_us,
            tries: 1,
        });
        self.next_send = self.next_send.saturating_add(1);
        Ok(packet)
    }

    /// Whether a packet with this hash is one this end sent and is still
    /// waiting on: a reflection, if it arrives here.
    pub(crate) fn is_outstanding(&self, hash: &[u8; SHA256_LEN]) -> bool {
        self.outstanding.iter().any(|o| o.hashes.contains(hash))
    }

    /// Takes a decrypted envelope and returns the messages now deliverable
    /// in order: none for a duplicate or one that arrived early.
    pub(crate) fn receive(&mut self, plaintext: &[u8]) -> Result<Vec<Vec<u8>>, LinkError> {
        let envelope = Envelope::parse(plaintext)?;
        if envelope.message_type != AMI_MESSAGE_TYPE {
            return Err(LinkError::Malformed);
        }
        let sequence = u32::from(envelope.sequence);
        if sequence < self.next_receive {
            return Ok(Vec::new());
        }
        if sequence >= self.next_receive.saturating_add(WINDOW_SPAN) {
            return Err(LinkError::Malformed);
        }
        self.early
            .entry(sequence)
            .or_insert_with(|| envelope.message.to_vec());
        let mut delivered = Vec::new();
        while let Some(message) = self.early.remove(&self.next_receive) {
            delivered.push(message);
            self.next_receive = self.next_receive.saturating_add(1);
        }
        Ok(delivered)
    }

    /// Clears the message `proof` acknowledges, once the peer's signature
    /// checks. Returns a round-trip sample if it was sent only once.
    pub(crate) fn acknowledge(
        &mut self,
        proof: &DeliveryProof,
        peer: &Ed25519Public,
        now_us: u64,
    ) -> Result<Option<u64>, LinkError> {
        let hash = proof.packet_hash();
        let index = self
            .outstanding
            .iter()
            .position(|o| o.hashes.contains(&hash))
            .ok_or(LinkError::Malformed)?;
        proof.verify_key(peer, &hash)?;
        let acked = self.outstanding.swap_remove(index);
        Ok((acked.tries == 1).then(|| now_us.saturating_sub(acked.first_sent_us)))
    }

    /// Seals again every message whose wait has passed.
    pub(crate) fn poll(
        &mut self,
        key: &TokenKey,
        id: LinkId,
        rtt_us: u64,
        now_us: u64,
    ) -> Result<Vec<LinkPacket>, LinkError> {
        let mut retries = Vec::new();
        for outstanding in &mut self.outstanding {
            if now_us < outstanding.deadline(rtt_us) {
                continue;
            }
            if outstanding.tries >= MAX_TRIES {
                return Err(LinkError::Unacknowledged);
            }
            let packet = seal_packet(key, id, CONTEXT_CHANNEL, &outstanding.envelope)?;
            outstanding.hashes.push(packet_hash(&packet.packet()));
            outstanding.tries = outstanding.tries.saturating_add(1);
            outstanding.last_sent_us = now_us;
            retries.push(packet);
        }
        Ok(retries)
    }

    pub(crate) fn next_deadline(&self, rtt_us: u64) -> Option<u64> {
        self.outstanding.iter().map(|o| o.deadline(rtt_us)).min()
    }

    pub(crate) fn outstanding(&self) -> usize {
        self.outstanding.len()
    }
}

impl Outstanding {
    /// When to send again: two and a half round trips, at least half a
    /// second, doubling with each try, at most a minute.
    fn deadline(&self, rtt_us: u64) -> u64 {
        let base = (rtt_us.saturating_mul(5) / 2).max(RETRY_MIN_US);
        let doublings = u32::from(self.tries.saturating_sub(1));
        let wait = base
            .saturating_mul(2_u64.saturating_pow(doublings))
            .min(RETRY_MAX_US);
        self.last_sent_us.saturating_add(wait)
    }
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
