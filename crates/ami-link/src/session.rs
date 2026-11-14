//! An open link (spec §9, decision register D23): a shared token key and a
//! measured round-trip time.
//!
//! The initiator's link is established once the proof verifies. The
//! responder's waits for the RTT packet, the first proof that the initiator
//! holds the key, and until then sends and accepts nothing. Both directions
//! use one key (*observe*).
//!
//! The token's MAC doesn't cover the packet's type or context byte, so a
//! sealed payload could be relabelled. Each end remembers the RTT packet's
//! token and refuses it as data. Replay and relabelling of data in general
//! are left to acknowledgements, which number their packets (D23).

use ami_crypto::{SHA256_LEN, Token, TokenKey, decrypt_token};
use ami_types::limits::LINK_MDU;
use ami_wire::{DestinationType, Packet, PacketType};

use crate::packet::{CONTEXT_LINK_RTT, CONTEXT_NONE, LinkPacket, is_addressed};
use crate::shape::is_token_shape;
use crate::{LinkError, LinkId};

/// One end of a link.
#[derive(Debug)]
pub struct Link {
    id: LinkId,
    key: TokenKey,
    state: State,
    /// The MAC of the RTT packet's token, refused as data.
    rtt_mac: Option<[u8; SHA256_LEN]>,
}

#[derive(Clone, Copy, Debug)]
enum State {
    AwaitingRtt { proof_sent_at_us: u64 },
    Established { rtt_us: u64 },
}

impl Link {
    pub(crate) const fn established(id: LinkId, key: TokenKey, rtt_us: u64) -> Self {
        Self {
            id,
            key,
            state: State::Established { rtt_us },
            rtt_mac: None,
        }
    }

    pub(crate) const fn awaiting_rtt(id: LinkId, key: TokenKey, proof_sent_at_us: u64) -> Self {
        Self {
            id,
            key,
            state: State::AwaitingRtt { proof_sent_at_us },
            rtt_mac: None,
        }
    }

    /// The link's ID.
    #[must_use]
    pub const fn id(&self) -> LinkId {
        self.id
    }

    /// Whether the link can send and receive data.
    #[must_use]
    pub const fn is_established(&self) -> bool {
        matches!(self.state, State::Established { .. })
    }

    /// The round-trip time measured during the handshake, in microseconds,
    /// once the link is established.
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
        if !self.is_for_link(packet, CONTEXT_LINK_RTT) {
            return Err(LinkError::Malformed);
        }
        self.decrypt(packet.payload)?;
        self.state = State::Established {
            rtt_us: now_us.saturating_sub(proof_sent_at_us),
        };
        self.remember_rtt(packet.payload);
        Ok(())
    }

    /// Seals `plaintext` into a data packet on the link.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotEstablished`], [`LinkError::TooLarge`] above
    /// [`LINK_MDU`] bytes, [`LinkError::Random`] or [`LinkError::Internal`].
    pub fn seal(&self, plaintext: &[u8]) -> Result<LinkPacket, LinkError> {
        if !self.is_established() {
            return Err(LinkError::NotEstablished);
        }
        self.seal_with_context(plaintext, CONTEXT_NONE)
    }

    /// Opens a data packet sent on the link. Its type, address and length
    /// are checked before the key is used.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotEstablished`], [`LinkError::Malformed`] if the packet
    /// isn't data on this link or carries the RTT packet's token, or
    /// [`LinkError::Decrypt`].
    pub fn open(&self, packet: &Packet<'_>) -> Result<Vec<u8>, LinkError> {
        if !self.is_established() {
            return Err(LinkError::NotEstablished);
        }
        if !self.is_for_link(packet, CONTEXT_NONE) || self.is_rtt_token(packet.payload) {
            return Err(LinkError::Malformed);
        }
        self.decrypt(packet.payload)
    }

    /// Remembers the RTT packet's token, so it can't be opened as data.
    pub(crate) fn remember_rtt(&mut self, token: &[u8]) {
        self.rtt_mac = token.last_chunk::<SHA256_LEN>().copied();
    }

    fn is_rtt_token(&self, payload: &[u8]) -> bool {
        payload.last_chunk::<SHA256_LEN>() == self.rtt_mac.as_ref()
    }

    pub(crate) fn seal_with_context(
        &self,
        plaintext: &[u8],
        context: u8,
    ) -> Result<LinkPacket, LinkError> {
        if plaintext.len() > LINK_MDU {
            return Err(LinkError::TooLarge { max: LINK_MDU });
        }
        let token = Token::encrypt(&self.key, plaintext).map_err(LinkError::from)?;
        Ok(LinkPacket::new(
            PacketType::Data,
            DestinationType::Link,
            self.id.destination(),
            context,
            token.into_bytes(),
        ))
    }

    fn is_for_link(&self, packet: &Packet<'_>, context: u8) -> bool {
        is_addressed(
            packet,
            PacketType::Data,
            DestinationType::Link,
            self.id.destination(),
            context,
        )
    }

    fn decrypt(&self, payload: &[u8]) -> Result<Vec<u8>, LinkError> {
        if !is_token_shape(payload.len(), 0) {
            return Err(LinkError::Decrypt);
        }
        decrypt_token(&self.key, payload).map_err(|_| LinkError::Decrypt)
    }
}
