//! Packets (spec §6, ADR 0004), parsed without copying.

use core::fmt;

use kouneli_types::limits::MTU;
use kouneli_types::{Destination, TRUNCATED_HASH_LEN};

use crate::Flags;
use crate::flags::HEADER_2;

/// Header length with one address: flags, hops, destination and context.
pub const HEADER_1_LEN: usize = 2 + TRUNCATED_HASH_LEN + 1;

/// Header length with a transport ID as well.
pub const HEADER_2_LEN: usize = HEADER_1_LEN + TRUNCATED_HASH_LEN;

/// Largest payload a packet may carry: what still fits in [`MTU`] once a
/// relay adds a transport ID (465 bytes, ADR 0004). Accepting more would only
/// fail later, when the packet is forwarded.
pub const MAX_PAYLOAD: usize = MTU - HEADER_2_LEN;

/// The address of the transport node a packet is routed through.
pub type TransportId = [u8; TRUNCATED_HASH_LEN];

/// A packet whose payload borrows from the bytes it was parsed from.
///
/// The header type isn't stored: a packet has header type 2 exactly when it
/// has a transport ID, so the two can't disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet<'a> {
    /// The flags byte's fields.
    pub flags: Flags,
    /// Hops travelled so far. Not covered by any signature.
    pub hops: u8,
    /// The transport node to route through, if any. Not signed.
    pub transport_id: Option<TransportId>,
    /// Where the packet is going.
    pub destination: Destination,
    /// The context byte. Its values aren't interpreted here.
    pub context: u8,
    /// Everything after the header.
    pub payload: &'a [u8],
}

/// Why bytes aren't a packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseError {
    /// The input is longer than the interface allows.
    Oversize,
    /// The input ends before the header does.
    Truncated,
    /// A flag Kouneli doesn't support is set: the interface access code.
    UnsupportedFlags,
    /// The flags combine in a way Kouneli rejects (see [`Flags::is_valid_with`]).
    InvalidFlags,
}

/// Why a packet can't be encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WireError {
    /// The encoded packet would be longer than the limit, or its payload
    /// longer than [`MAX_PAYLOAD`].
    Oversize,
    /// The flags don't fit the packet (see [`Flags::is_valid_with`]).
    InvalidFlags,
}

impl<'a> Packet<'a> {
    /// Parses `bytes`, which may be at most `max_len` long: the interface's
    /// limit, capped at [`MTU`]. Larger input is rejected before any of it is
    /// read.
    ///
    /// This layer has no payload length field, so it can't see trailing bytes.
    /// The parsers for each payload type reject them.
    ///
    /// # Errors
    ///
    /// A [`ParseError`] if the input or its payload is too long, it ends
    /// inside the header, or its flags are unsupported or invalid.
    pub fn parse(bytes: &'a [u8], max_len: usize) -> Result<Self, ParseError> {
        if bytes.len() > max_len.min(MTU) {
            return Err(ParseError::Oversize);
        }
        let (&flag_byte, rest) = bytes.split_first().ok_or(ParseError::Truncated)?;
        let flags = Flags::from_byte(flag_byte)?;
        let header_2 = flag_byte & HEADER_2 != 0;
        if !flags.is_valid_with(header_2) {
            return Err(ParseError::InvalidFlags);
        }
        let (&hops, rest) = rest.split_first().ok_or(ParseError::Truncated)?;
        let (transport_id, rest) = if !header_2 {
            (None, rest)
        } else {
            let (id, rest) = rest
                .split_first_chunk::<TRUNCATED_HASH_LEN>()
                .ok_or(ParseError::Truncated)?;
            (Some(*id), rest)
        };
        let (destination, rest) = rest
            .split_first_chunk::<TRUNCATED_HASH_LEN>()
            .ok_or(ParseError::Truncated)?;
        let (&context, payload) = rest.split_first().ok_or(ParseError::Truncated)?;
        if payload.len() > MAX_PAYLOAD {
            return Err(ParseError::Oversize);
        }
        Ok(Self {
            flags,
            hops,
            transport_id,
            destination: Destination::from_bytes(*destination),
            context,
            payload,
        })
    }

    /// Length of the encoded packet.
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        let header = if self.transport_id.is_some() {
            HEADER_2_LEN
        } else {
            HEADER_1_LEN
        };
        header.saturating_add(self.payload.len())
    }

    /// Encodes the packet, which may be at most `max_len` long (capped at
    /// [`MTU`]). Anything `encode` accepts, [`Packet::parse`] accepts too.
    ///
    /// # Errors
    ///
    /// [`WireError::Oversize`] if the packet or its payload is too long, or
    /// [`WireError::InvalidFlags`] if its flags don't fit it.
    pub fn encode(&self, max_len: usize) -> Result<Vec<u8>, WireError> {
        if !self.flags.is_valid_with(self.transport_id.is_some()) {
            return Err(WireError::InvalidFlags);
        }
        let len = self.encoded_len();
        if len > max_len.min(MTU) || self.payload.len() > MAX_PAYLOAD {
            return Err(WireError::Oversize);
        }
        let mut out = Vec::with_capacity(len);
        out.push(self.flags.to_byte(self.transport_id.is_some()));
        out.push(self.hops);
        if let Some(id) = &self.transport_id {
            out.extend_from_slice(id);
        }
        out.extend_from_slice(self.destination.as_bytes());
        out.push(self.context);
        out.extend_from_slice(self.payload);
        Ok(out)
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Oversize => "packet is longer than the interface allows",
            Self::Truncated => "packet ends inside its header",
            Self::UnsupportedFlags => "packet sets an unsupported flag",
            Self::InvalidFlags => "packet's flags don't fit together",
        })
    }
}

impl std::error::Error for ParseError {}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Oversize => "packet would be longer than the limit",
            Self::InvalidFlags => "packet's flags don't fit it",
        })
    }
}

impl std::error::Error for WireError {}
