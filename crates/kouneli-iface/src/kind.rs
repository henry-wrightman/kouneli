//! What each interface carries (decision register D27).

use core::fmt;

use kouneli_types::limits::MTU;
use kouneli_wire::HEADER_1_LEN;

/// A kind of interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum InterfaceKind {
    /// A TCP connection to one peer, carrying framed packets.
    Tcp,
    /// UDP broadcast on a local network, one packet per datagram.
    Udp,
    /// A LoRa radio through RNode firmware over a serial port (D66). Every
    /// node in range hears each packet.
    Rnode,
    /// A Bluetooth LE connection to one phone, carrying framed packets in
    /// GATT chunks (ADR 0007).
    Bluetooth,
    /// A packet radio through a KISS TNC, over a serial port or a software
    /// TNC's TCP port (ADR 0015, D103). Every node in range hears each
    /// packet.
    Kiss,
    /// A WebSocket connection from one browser to the gateway, one packet a
    /// binary message (ADR 0014). `kouneli-ws` drives it.
    WebSocket,
}

/// Default bitrate for the announce budget, in bits a second (*provisional*).
const DEFAULT_BITRATE_BPS: u64 = 10_000_000;
/// An RNode's, unless configured: about LoRa's slowest usual setting, SF12
/// at 125 kHz (*provisional*).
const RNODE_DEFAULT_BITRATE_BPS: u64 = 300;
/// A Bluetooth LE connection's, until phones are measured (*provisional*,
/// ADR 0007).
const BLUETOOTH_DEFAULT_BITRATE_BPS: u64 = 100_000;
/// A KISS TNC's, unless configured: 1,200 baud packet radio.
const KISS_DEFAULT_BITRATE_BPS: u64 = 1_200;

impl InterfaceKind {
    /// The largest packet the interface carries. Payload limits follow from
    /// it and the delivery mode (spec §6, §12); a radio's smaller
    /// single-frame size (§11) comes with RNode.
    #[must_use]
    pub const fn mtu(self) -> usize {
        MTU
    }

    /// Whether every node on the medium hears each packet, as on UDP
    /// broadcast, rather than one peer, as on a TCP connection (D21).
    #[must_use]
    pub const fn is_shared(self) -> bool {
        matches!(self, Self::Udp | Self::Rnode | Self::Kiss)
    }

    /// Whether it is a radio, which browsers' announces skip (spec §7, D135).
    #[must_use]
    pub const fn is_radio(self) -> bool {
        match self {
            Self::Rnode | Self::Kiss | Self::Bluetooth => true,
            Self::Tcp | Self::Udp | Self::WebSocket => false,
        }
    }

    /// The bitrate the announce budget assumes unless configured.
    #[must_use]
    pub const fn default_bitrate_bps(self) -> u64 {
        match self {
            Self::Tcp | Self::Udp | Self::WebSocket => DEFAULT_BITRATE_BPS,
            Self::Rnode => RNODE_DEFAULT_BITRATE_BPS,
            Self::Bluetooth => BLUETOOTH_DEFAULT_BITRATE_BPS,
            Self::Kiss => KISS_DEFAULT_BITRATE_BPS,
        }
    }
}

/// Why a packet or datagram was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IfaceError {
    /// Larger than the MTU.
    TooLarge,
    /// Shorter than a packet header.
    TooShort,
    /// The interface's outbound queue is full.
    QueueFull,
    /// The interface has closed.
    Closed,
    /// A packet to seal with an access code that already has the flag.
    Flagged,
}

impl fmt::Display for IfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "larger than the MTU",
            Self::TooShort => "shorter than a packet header",
            Self::QueueFull => "the interface's outbound queue is full",
            Self::Closed => "the interface has closed",
            Self::Flagged => "the packet already has the access code flag",
        })
    }
}

impl std::error::Error for IfaceError {}

/// The packet in a UDP datagram: the whole datagram, once its size is
/// checked. The packet itself is parsed later.
///
/// The driver must read into a buffer of at least the MTU plus one byte, or
/// an oversized datagram is cut to fit and passes this check.
///
/// # Errors
///
/// [`IfaceError::TooLarge`] or [`IfaceError::TooShort`].
pub fn datagram(bytes: &[u8]) -> Result<&[u8], IfaceError> {
    if bytes.len() > MTU {
        return Err(IfaceError::TooLarge);
    }
    if bytes.len() < HEADER_1_LEN {
        return Err(IfaceError::TooShort);
    }
    Ok(bytes)
}
