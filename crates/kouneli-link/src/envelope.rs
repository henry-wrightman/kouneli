//! The envelope that numbers each message on a link (decision register D24).
//!
//! Layout, *observe*: a 2-byte message type, a 2-byte sequence number and a
//! 2-byte length, all big-endian, then exactly that many bytes of message.

use crate::LinkError;

/// Length of the envelope's header.
pub const ENVELOPE_LEN: usize = 6;

/// The message type of application messages from the link's initiator.
/// Each direction has its own, so a packet reflected back to its sender
/// doesn't parse there (decision register D24).
pub const INITIATOR_MESSAGE_TYPE: u16 = 0x0001;

/// The message type of application messages from the link's responder.
pub const RESPONDER_MESSAGE_TYPE: u16 = 0x0002;

/// One numbered message, borrowing its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Envelope<'a> {
    /// What the message is.
    pub message_type: u16,
    /// Its place in the sender's sequence.
    pub sequence: u16,
    /// The message itself.
    pub message: &'a [u8],
}

impl<'a> Envelope<'a> {
    /// Parses an envelope. The length field must match the bytes that follow
    /// exactly.
    ///
    /// # Errors
    ///
    /// [`LinkError::Malformed`] if the bytes are short or the length differs.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, LinkError> {
        let (header, message) = bytes
            .split_first_chunk::<ENVELOPE_LEN>()
            .ok_or(LinkError::Malformed)?;
        let [type_hi, type_lo, seq_hi, seq_lo, len_hi, len_lo] = *header;
        let len = usize::from(u16::from_be_bytes([len_hi, len_lo]));
        if len != message.len() {
            return Err(LinkError::Malformed);
        }
        Ok(Self {
            message_type: u16::from_be_bytes([type_hi, type_lo]),
            sequence: u16::from_be_bytes([seq_hi, seq_lo]),
            message,
        })
    }

    /// The envelope's bytes.
    ///
    /// # Errors
    ///
    /// [`LinkError::TooLarge`] if the message is longer than a length field
    /// can say.
    pub fn encode(&self) -> Result<Vec<u8>, LinkError> {
        let len = u16::try_from(self.message.len()).map_err(|_| LinkError::TooLarge {
            max: usize::from(u16::MAX),
        })?;
        let mut out = Vec::with_capacity(ENVELOPE_LEN.saturating_add(self.message.len()));
        out.extend_from_slice(&self.message_type.to_be_bytes());
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(self.message);
        Ok(out)
    }
}
