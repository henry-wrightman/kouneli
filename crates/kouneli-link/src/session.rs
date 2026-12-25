//! An open link (spec §9, §10, decision register D23, D24): a shared token
//! key, a signing key for acknowledgements, the peer's signing key, a
//! measured round-trip time and numbered messages.
//!
//! The initiator's link is established once the proof verifies. The
//! responder's waits for the RTT packet or the initiator's first message,
//! either of which proves that the initiator holds the key, and until then
//! sends nothing. Both directions
//! use one key (*observe*).
//!
//! The token's MAC doesn't cover the packet's type or context byte, so a
//! sealed payload could be relabelled. Data therefore travels only as
//! numbered messages in the channel context, delivered once and in order.
//! Each direction has its own message type, so a packet reflected back to
//! its sender doesn't parse, and each end refuses the RTT packet's token.

use kouneli_crypto::{Ed25519Public, Ed25519Secret, SHA256_LEN, TokenKey, decrypt_token};
use kouneli_wire::{DestinationType, Packet, PacketType};

use crate::channel::{CONTEXT_CHANNEL, Channel, Role, seal_packet};
use crate::control::Keepalives;
use crate::packet::{CONTEXT_LINK_RTT, CONTEXT_NONE, LinkPacket, is_addressed};
use crate::shape::is_token_shape;
use crate::table::{Classifier, untagged};
use crate::{DeliveryProof, LinkError, LinkId};

/// One end of a link.
#[derive(Debug)]
pub struct Link {
    id: LinkId,
    keys: LinkKeys,
    state: State,
    /// The MAC of the RTT packet's token, refused as a message.
    rtt_mac: Option<[u8; SHA256_LEN]>,
    channel: Channel,
    pub(crate) keepalives: Keepalives,
    /// Reads a message's tag (D60).
    classify: Classifier,
}

/// A link's keys: the token key both ends share, this end's signing key for
/// acknowledgements, and the peer's.
#[derive(Debug)]
pub(crate) struct LinkKeys {
    pub(crate) token: TokenKey,
    pub(crate) signing: Ed25519Secret,
    pub(crate) peer: Ed25519Public,
}

#[derive(Clone, Copy, Debug)]
enum State {
    AwaitingRtt { proof_sent_at_us: u64 },
    Established { rtt_us: u64 },
}

/// What a message packet brought: the messages now deliverable, in order,
/// and the acknowledgement to send back.
#[derive(Debug)]
pub struct Received {
    /// Messages to deliver, oldest first. Empty for a duplicate or for one
    /// that arrived ahead of a gap.
    pub messages: Vec<Vec<u8>>,
    /// Whether the packet was a copy of one already received: proved again,
    /// but not news, so it doesn't show the peer is still there.
    pub duplicate: bool,
    /// The acknowledgement to send, even for a duplicate.
    pub proof: LinkPacket,
}

impl Link {
    pub(crate) fn established(id: LinkId, keys: LinkKeys, rtt_us: u64) -> Self {
        Self::new(id, keys, Role::Initiator, State::Established { rtt_us })
    }

    pub(crate) fn awaiting_rtt(id: LinkId, keys: LinkKeys, proof_sent_at_us: u64) -> Self {
        Self::new(
            id,
            keys,
            Role::Responder,
            State::AwaitingRtt { proof_sent_at_us },
        )
    }

    const fn new(id: LinkId, keys: LinkKeys, role: Role, state: State) -> Self {
        Self {
            id,
            keys,
            state,
            rtt_mac: None,
            channel: Channel::new(role),
            keepalives: Keepalives::NONE,
            classify: untagged,
        }
    }

    /// Tags this link's messages and their retries with what `classify`
    /// reads from each message (D60).
    pub(crate) fn set_classifier(&mut self, classify: Classifier) {
        self.classify = classify;
    }

    /// The sequence number the next message sent will take.
    pub(crate) const fn next_sequence(&self) -> u32 {
        self.channel.next_sequence()
    }

    /// The link's ID.
    #[must_use]
    pub const fn id(&self) -> LinkId {
        self.id
    }

    /// Whether the link can send and receive messages.
    #[must_use]
    pub const fn is_established(&self) -> bool {
        matches!(self.state, State::Established { .. })
    }

    /// The smoothed round-trip time in microseconds, once the link is
    /// established: first the handshake's, then updated by acknowledgements.
    #[must_use]
    pub const fn rtt_us(&self) -> Option<u64> {
        match self.state {
            State::Established { rtt_us } => Some(rtt_us),
            State::AwaitingRtt { .. } => None,
        }
    }

    /// Completes the responder's side with the initiator's RTT packet,
    /// received at `now_us`. Its contents are ignored: the responder measures
    /// its own round trip, from sending the proof. A packet that fails
    /// leaves the link waiting, and a resent copy after success is refused.
    ///
    /// # Errors
    ///
    /// [`LinkError::Malformed`] if the link isn't waiting or the packet isn't
    /// this link's RTT packet, and [`LinkError::Decrypt`] if it doesn't open.
    pub fn accept_rtt(&mut self, packet: &Packet<'_>, now_us: u64) -> Result<(), LinkError> {
        let State::AwaitingRtt { proof_sent_at_us } = self.state else {
            return Err(LinkError::Malformed);
        };
        if !self.is_data_for_link(packet, CONTEXT_LINK_RTT) {
            return Err(LinkError::Malformed);
        }
        self.decrypt(packet.payload)?;
        self.state = State::Established {
            rtt_us: now_us.saturating_sub(proof_sent_at_us),
        };
        self.remember_rtt(packet.payload);
        Ok(())
    }

    /// Sends `message` as the next numbered message, at `now_us`. It stays
    /// outstanding until acknowledged.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotEstablished`], [`LinkError::TooLarge`] above
    /// `CHANNEL_MDU` bytes, [`LinkError::WindowFull`] while
    /// [`crate::CHANNEL_WINDOW`] messages are outstanding,
    /// [`LinkError::Exhausted`] once 65,536 messages have been sent, or
    /// [`LinkError::Random`] or [`LinkError::Internal`].
    pub fn send(&mut self, message: &[u8], now_us: u64) -> Result<LinkPacket, LinkError> {
        let tag = (self.classify)(message);
        self.send_tagged(message, tag, now_us)
    }

    /// Sends `message` with `tag` in place of the classifier's (D60, D137).
    ///
    /// # Errors
    ///
    /// As [`Link::send`].
    pub fn send_tagged(
        &mut self,
        message: &[u8],
        tag: Option<u8>,
        now_us: u64,
    ) -> Result<LinkPacket, LinkError> {
        if !self.is_established() {
            return Err(LinkError::NotEstablished);
        }
        self.channel
            .send(&self.keys.token, self.id, message, tag, now_us)
    }

    /// Opens a message packet received at `now_us`. Its type, address and
    /// length are checked before the key is used. Proves every packet that
    /// opens, even a recent duplicate.
    ///
    /// A responder still waiting for the RTT packet takes the initiator's
    /// first message as the same proof that the initiator holds the key, and
    /// is established by it, so a lost RTT packet costs nothing once the
    /// initiator sends (D25).
    ///
    /// # Errors
    ///
    /// [`LinkError::Malformed`] if the packet isn't a message on this link,
    /// is the RTT packet, is this end's own reflected back, or its envelope
    /// or sequence number doesn't fit, or [`LinkError::Decrypt`].
    pub fn receive(&mut self, packet: &Packet<'_>, now_us: u64) -> Result<Received, LinkError> {
        if !self.is_data_for_link(packet, CONTEXT_CHANNEL) || self.is_rtt_token(packet.payload) {
            return Err(LinkError::Malformed);
        }
        let plaintext = self.decrypt(packet.payload)?;
        let delivered = self.channel.receive(&plaintext)?;
        if let State::AwaitingRtt { proof_sent_at_us } = self.state {
            self.state = State::Established {
                rtt_us: now_us.saturating_sub(proof_sent_at_us),
            };
        }
        let duplicate = delivered.is_none();
        let messages = delivered.unwrap_or_default();
        // Untagged: an acknowledgement keeps the peer's link alive whatever
        // this node is busy sending (D60).
        let proof = DeliveryProof::signed_with(&self.keys.signing, packet);
        let proof = LinkPacket::new(
            PacketType::Proof,
            DestinationType::Link,
            self.id.destination(),
            CONTEXT_NONE,
            proof.to_bytes().to_vec(),
        );
        Ok(Received {
            messages,
            duplicate,
            proof,
        })
    }

    /// Takes the peer's acknowledgement, received at `now_us`. The proof's
    /// hash must match an outstanding packet before its signature is
    /// checked.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotEstablished`], [`LinkError::Malformed`] if the packet
    /// isn't an acknowledgement on this link or matches nothing outstanding,
    /// or [`LinkError::BadProof`] if the peer didn't sign it.
    pub fn accept_ack(&mut self, packet: &Packet<'_>, now_us: u64) -> Result<(), LinkError> {
        self.accept_ack_numbered(packet, now_us).map(|_| ())
    }

    /// As [`Link::accept_ack`], returning the acknowledged message's
    /// sequence number.
    pub(crate) fn accept_ack_numbered(
        &mut self,
        packet: &Packet<'_>,
        now_us: u64,
    ) -> Result<u32, LinkError> {
        let State::Established { rtt_us } = self.state else {
            return Err(LinkError::NotEstablished);
        };
        let proof = self.ack_in(packet)?;
        let (sequence, sample) = self.channel.acknowledge(&proof, &self.keys.peer, now_us)?;
        if let Some(sample) = sample {
            let smoothed = rtt_us.saturating_mul(7).saturating_add(sample) / 8;
            self.state = State::Established { rtt_us: smoothed };
        }
        Ok(sequence)
    }

    /// Whether `packet` would reach the signature check in
    /// [`Link::accept_ack`]: an acknowledgement on this established link, of
    /// the right shape, naming a message still awaited (D63).
    pub(crate) fn ack_needs_check(&self, packet: &Packet<'_>) -> bool {
        matches!(self.state, State::Established { .. })
            && self
                .ack_in(packet)
                .is_ok_and(|proof| self.channel.awaits(&proof.packet_hash()))
    }

    /// Whether that check is one the acknowledged transmission covers, so
    /// it needs no budget (ADR 0020): only on a link this end opened, since
    /// a responder's messages answer what its peer sent.
    pub(crate) fn ack_check_is_covered(&self, packet: &Packet<'_>) -> bool {
        self.is_initiator()
            && self.ack_needs_check(packet)
            && self
                .ack_in(packet)
                .is_ok_and(|proof| self.channel.covers(&proof.packet_hash()))
    }

    /// The acknowledgement `packet` carries, if it is addressed as one on
    /// this link and parses. Nothing in it is trusted yet.
    fn ack_in(&self, packet: &Packet<'_>) -> Result<DeliveryProof, LinkError> {
        let addressed = is_addressed(
            packet,
            PacketType::Proof,
            DestinationType::Link,
            self.id.destination(),
            CONTEXT_NONE,
        );
        if !addressed {
            return Err(LinkError::Malformed);
        }
        DeliveryProof::parse(packet.payload)
    }

    /// Sends again every message whose acknowledgement is overdue at
    /// `now_us`.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotEstablished`], [`LinkError::Unacknowledged`] once a
    /// message has gone unacknowledged after [`crate::MAX_TRIES`] tries, when
    /// the caller closes the link, or [`LinkError::Random`] or
    /// [`LinkError::Internal`].
    pub fn poll(&mut self, now_us: u64) -> Result<Vec<LinkPacket>, LinkError> {
        let State::Established { rtt_us } = self.state else {
            return Err(LinkError::NotEstablished);
        };
        self.channel.poll(&self.keys.token, self.id, rtt_us, now_us)
    }

    /// When [`Link::poll`] next has something to send, if anything is
    /// outstanding.
    #[must_use]
    pub fn next_deadline(&self) -> Option<u64> {
        let rtt_us = self.rtt_us()?;
        self.channel.next_deadline(rtt_us)
    }

    /// Messages sent and not yet acknowledged.
    #[must_use]
    pub fn outstanding(&self) -> usize {
        self.channel.outstanding()
    }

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

    /// Seals `plaintext` on the link in `context`.
    pub(crate) fn seal_in(&self, context: u8, plaintext: &[u8]) -> Result<LinkPacket, LinkError> {
        seal_packet(&self.keys.token, self.id, context, plaintext)
    }

    /// Seals the RTT packet and remembers its token.
    pub(crate) fn seal_rtt(&mut self, plaintext: &[u8]) -> Result<LinkPacket, LinkError> {
        let packet = seal_packet(&self.keys.token, self.id, CONTEXT_LINK_RTT, plaintext)?;
        self.remember_rtt(packet.packet().payload);
        Ok(packet)
    }

    fn remember_rtt(&mut self, token: &[u8]) {
        self.rtt_mac = token.last_chunk::<SHA256_LEN>().copied();
    }

    fn is_rtt_token(&self, payload: &[u8]) -> bool {
        payload.last_chunk::<SHA256_LEN>() == self.rtt_mac.as_ref()
    }

    /// Whether this end opened the link.
    pub(crate) const fn is_initiator(&self) -> bool {
        matches!(self.channel.role(), Role::Initiator)
    }

    pub(crate) fn is_data_for_link(&self, packet: &Packet<'_>, context: u8) -> bool {
        is_addressed(
            packet,
            PacketType::Data,
            DestinationType::Link,
            self.id.destination(),
            context,
        )
    }

    pub(crate) fn decrypt(&self, payload: &[u8]) -> Result<Vec<u8>, LinkError> {
        if !is_token_shape(payload.len(), 0) {
            return Err(LinkError::Decrypt);
        }
        decrypt_token(&self.keys.token, payload).map_err(|_| LinkError::Decrypt)
    }
}
