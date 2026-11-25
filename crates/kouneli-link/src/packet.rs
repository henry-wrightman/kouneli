//! Link IDs and the packets a link sends (ADR 0004, decision register D23).
//!
//! The context byte values and the link ID's inputs are *observe*: the
//! interop rig must confirm them against the pinned reference.

use kouneli_types::{Destination, TRUNCATED_HASH_LEN};
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation, packet_hash};

use crate::handshake::{LINK_REQUEST_LEN, without_signalling};

/// Context byte of a link proof, the handshake's second packet (*observe*).
pub const CONTEXT_LINK_PROOF: u8 = 0xFF;

/// Context byte of the RTT packet, the handshake's third (*observe*).
pub const CONTEXT_LINK_RTT: u8 = 0xFE;

/// Context byte of a link request and of plain link data.
pub(crate) const CONTEXT_NONE: u8 = 0;

/// Names a link. Packets on the link are addressed to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LinkId([u8; TRUNCATED_HASH_LEN]);

impl LinkId {
    /// The ID of the link a request opens: the request's packet hash
    /// without any signalling bytes (D50), truncated. Relays change
    /// neither, so both ends agree. The interop rig confirmed this against
    /// the reference's own link ID.
    #[must_use]
    pub fn of_request(request: &Packet<'_>) -> Self {
        let payload = without_signalling(request.payload, LINK_REQUEST_LEN);
        let hash = packet_hash(&Packet {
            payload,
            ..*request
        });
        let mut id = [0; TRUNCATED_HASH_LEN];
        for (to, from) in id.iter_mut().zip(hash.iter()) {
            *to = *from;
        }
        Self(id)
    }

    /// The link a packet addressed to `destination` would be on.
    #[must_use]
    pub const fn from_destination(destination: Destination) -> Self {
        Self(*destination.as_bytes())
    }

    /// The ID's bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; TRUNCATED_HASH_LEN] {
        &self.0
    }

    /// The ID as the destination of the link's packets.
    #[must_use]
    pub const fn destination(&self) -> Destination {
        Destination::from_bytes(self.0)
    }
}

/// A packet a link sends, with its payload owned. [`LinkPacket::packet`]
/// gives it as a [`Packet`] with no hops and no transport ID; routing may set
/// those, and they don't change its hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkPacket {
    packet_type: PacketType,
    destination_type: DestinationType,
    destination: Destination,
    context: u8,
    payload: Vec<u8>,
    tag: Option<u8>,
}

impl LinkPacket {
    pub(crate) const fn new(
        packet_type: PacketType,
        destination_type: DestinationType,
        destination: Destination,
        context: u8,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            packet_type,
            destination_type,
            destination,
            context,
            payload,
            tag: None,
        }
    }

    /// This packet, tagged `tag` (decision register D60).
    pub(crate) const fn tagged(mut self, tag: Option<u8>) -> Self {
        self.tag = tag;
        self
    }

    /// The tag the table's classifier read from the message this packet
    /// carries, or for a retry the highest tag of the messages that may wait
    /// on it at the receiver, acknowledged or not (D60), so the node can
    /// queue it in that class. `None` for handshake,
    /// acknowledgement, keepalive and close packets, and from a table with
    /// no classifier.
    #[must_use]
    pub const fn tag(&self) -> Option<u8> {
        self.tag
    }

    /// The packet, borrowing its payload.
    #[must_use]
    pub fn packet(&self) -> Packet<'_> {
        unrouted(
            self.packet_type,
            self.destination_type,
            self.destination,
            self.context,
            &self.payload,
        )
    }
}

/// A packet with no hops and no transport ID yet.
pub(crate) const fn unrouted(
    packet_type: PacketType,
    destination_type: DestinationType,
    destination: Destination,
    context: u8,
    payload: &[u8],
) -> Packet<'_> {
    Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type,
            packet_type,
        },
        hops: 0,
        transport_id: None,
        destination,
        context,
        payload,
    }
}

/// Whether `packet` has this type, destination type, destination and
/// context. Hops, the transport ID, propagation and the unsigned context
/// flag are ignored, as relays may change them.
pub(crate) fn is_addressed(
    packet: &Packet<'_>,
    packet_type: PacketType,
    destination_type: DestinationType,
    destination: Destination,
    context: u8,
) -> bool {
    packet.flags.packet_type == packet_type
        && packet.flags.destination_type == destination_type
        && packet.destination == destination
        && packet.context == context
}
