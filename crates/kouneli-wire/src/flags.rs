//! The flags byte (ADR 0004), most significant bit first:
//!
//! | Bits | Field |
//! | --- | --- |
//! | 7 | Interface access code present (not supported yet) |
//! | 6 | Header type: 0 for one address, 1 for a transport ID as well |
//! | 5 | Context flag |
//! | 4 | Propagation: broadcast or transport |
//! | 3–2 | Destination type: single, group, plain, link |
//! | 1–0 | Packet type: data, announce, link request, proof |

use crate::ParseError;

const ACCESS_CODE: u8 = 0b1000_0000;
pub(crate) const HEADER_2: u8 = 0b0100_0000;
const CONTEXT: u8 = 0b0010_0000;
const TRANSPORT: u8 = 0b0001_0000;
const DESTINATION_MASK: u8 = 0b0000_1100;
const PACKET_MASK: u8 = 0b0000_0011;

/// How a packet travels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Propagation {
    /// Sent to every neighbour.
    Broadcast,
    /// Routed through a transport node.
    Transport,
}

/// What kind of destination a packet is addressed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DestinationType {
    /// One identity, encrypted to its key.
    Single,
    /// A group sharing a key.
    Group,
    /// Unencrypted.
    Plain,
    /// An established link.
    Link,
}

/// What a packet carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PacketType {
    /// Application or protocol data.
    Data,
    /// An announcement of a destination and its keys.
    Announce,
    /// The first packet of a link handshake.
    LinkRequest,
    /// A proof, such as a link proof or a delivery receipt.
    Proof,
}

/// The flags byte, minus the header type, which follows from whether a packet
/// has a transport ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Flags {
    /// The context flag (bit 5).
    pub context_flag: bool,
    /// How the packet travels.
    pub propagation: Propagation,
    /// What kind of destination it is addressed to.
    pub destination_type: DestinationType,
    /// What it carries.
    pub packet_type: PacketType,
}

impl Flags {
    /// Decodes a flags byte.
    ///
    /// # Errors
    ///
    /// [`ParseError::UnsupportedFlags`] if the interface access code bit is
    /// set: on an interface with a code, [`crate::AccessCode::open`] clears it
    /// first, and on one without, the packet is dropped (spec §6, §13).
    pub const fn from_byte(byte: u8) -> Result<Self, ParseError> {
        if byte & ACCESS_CODE != 0 {
            return Err(ParseError::UnsupportedFlags);
        }
        let propagation = if byte & TRANSPORT == 0 {
            Propagation::Broadcast
        } else {
            Propagation::Transport
        };
        let destination_type = match byte & DESTINATION_MASK {
            0b0000_0000 => DestinationType::Single,
            0b0000_0100 => DestinationType::Group,
            0b0000_1000 => DestinationType::Plain,
            _ => DestinationType::Link,
        };
        let packet_type = match byte & PACKET_MASK {
            0b00 => PacketType::Data,
            0b01 => PacketType::Announce,
            0b10 => PacketType::LinkRequest,
            _ => PacketType::Proof,
        };
        Ok(Self {
            context_flag: byte & CONTEXT != 0,
            propagation,
            destination_type,
            packet_type,
        })
    }

    /// Whether a packet with these flags carries, sets up or announces
    /// encrypted traffic, so it may not be sent on an interface configured
    /// for amateur use (spec §7, CRYPTO-1, decision register D64, D65).
    ///
    /// An announce is signed, not encrypted, unless it carries a ratchet key
    /// (the context flag), which asks others to encrypt to it. A link
    /// request's only use is an encrypted link. Packets to plain
    /// destinations are sent as they are; everything else to a single,
    /// group or link destination is encrypted or proves encrypted traffic.
    #[must_use]
    pub const fn carries_encryption(self) -> bool {
        match (self.packet_type, self.destination_type) {
            (PacketType::Announce, _) => self.context_flag,
            (PacketType::LinkRequest, _) => true,
            (_, DestinationType::Plain) => false,
            (_, DestinationType::Single | DestinationType::Group | DestinationType::Link) => true,
        }
    }

    /// Whether these flags make sense with the given header type. Until the
    /// interop rig shows the reference's behaviour, Kouneli takes the stricter
    /// reading of the spec and ADR 0004 (decision register D7):
    ///
    /// - header type 2 (a transport ID) exactly when propagation is
    ///   [`Propagation::Transport`];
    /// - announces and link requests only to [`DestinationType::Single`],
    ///   since an announce binds a destination to one identity's keys (§8).
    #[must_use]
    pub const fn is_valid_with(self, header_2: bool) -> bool {
        let transport = matches!(self.propagation, Propagation::Transport);
        let needs_single = matches!(
            self.packet_type,
            PacketType::Announce | PacketType::LinkRequest
        );
        let single = matches!(self.destination_type, DestinationType::Single);
        header_2 == transport && (single || !needs_single)
    }

    /// Encodes the flags byte, with header type 2 if `header_2` is set.
    #[must_use]
    pub const fn to_byte(self, header_2: bool) -> u8 {
        let header = if header_2 { HEADER_2 } else { 0 };
        let context = if self.context_flag { CONTEXT } else { 0 };
        let propagation = match self.propagation {
            Propagation::Broadcast => 0,
            Propagation::Transport => TRANSPORT,
        };
        let destination = match self.destination_type {
            DestinationType::Single => 0b0000_0000,
            DestinationType::Group => 0b0000_0100,
            DestinationType::Plain => 0b0000_1000,
            DestinationType::Link => 0b0000_1100,
        };
        let packet = match self.packet_type {
            PacketType::Data => 0b00,
            PacketType::Announce => 0b01,
            PacketType::LinkRequest => 0b10,
            PacketType::Proof => 0b11,
        };
        header | context | propagation | destination | packet
    }
}
