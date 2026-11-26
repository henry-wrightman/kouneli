//! Path requests (spec §8, decision register D44): a node with no path to a
//! destination broadcasts a request for it, and the destination answers with
//! a fresh announce marked as a path response.
//!
//! A request is a data packet to the plain destination named
//! `rnstransport.path.request`, with no transport ID. Its payload is the
//! destination wanted (16 bytes), then the requester's transport ID (16) if
//! it is a transport node, then a tag of 1 to 16 bytes that tells requests
//! apart. A payload over 32 bytes carries a transport ID. The name, the
//! layout and the response's context byte are *observe* until the interop
//! rig confirms them.

use std::sync::OnceLock;

use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{Aspect, Destination, TRUNCATED_HASH_LEN};

use crate::naming::{NameHash, plain_destination_hash};
use crate::{DestinationType, Flags, Packet, PacketType, Propagation, TransportId};

/// The name path requests are sent to (*observe*).
pub const PATH_REQUEST_NAME: &str = "rnstransport.path.request";

/// The context byte of an announce sent in answer to a path request
/// (*observe*).
pub const CONTEXT_PATH_RESPONSE: u8 = 0x0B;

/// Longest tag a request carries; a longer one is refused.
pub const PATH_REQUEST_TAG_MAX: usize = 16;

/// A request for a path to one destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathRequest {
    destination: Destination,
    transport_id: Option<TransportId>,
    tag: [u8; PATH_REQUEST_TAG_MAX],
    tag_len: usize,
    hops: u8,
}

/// Why a packet isn't a path request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathRequestError {
    /// Not a plain data packet to the path request destination, with no
    /// transport ID and context 0.
    NotARequest,
    /// The payload has no tag, or is longer than a transport ID and a full
    /// tag allow.
    BadLength,
}

/// The plain destination path requests are sent to.
#[must_use]
pub fn path_request_destination() -> Destination {
    static DESTINATION: OnceLock<Destination> = OnceLock::new();
    *DESTINATION.get_or_init(|| {
        // The name is a valid aspect, so this never falls back.
        Aspect::new(PATH_REQUEST_NAME)
            .map_or(Destination::from_bytes([0; TRUNCATED_HASH_LEN]), |name| {
                plain_destination_hash(&NameHash::of(&name))
            })
    })
}

impl PathRequest {
    /// A request for `destination`, from a transport node if `transport_id`
    /// is set, told apart from others by `tag`.
    #[must_use]
    pub const fn new(
        destination: Destination,
        transport_id: Option<TransportId>,
        tag: [u8; PATH_REQUEST_TAG_MAX],
    ) -> Self {
        Self {
            destination,
            transport_id,
            tag,
            tag_len: PATH_REQUEST_TAG_MAX,
            hops: 0,
        }
    }

    /// The same request, passed on by the transport node `transport_id`
    /// one hop further: the destination and tag are kept, so nodes that saw
    /// it already can tell it is the same request (D46). `None` past the
    /// hop limit (spec §8).
    #[must_use]
    pub fn relayed(&self, transport_id: TransportId) -> Option<Self> {
        let hops = self.hops.checked_add(1).filter(|hops| *hops <= MAX_HOPS)?;
        Some(Self {
            transport_id: Some(transport_id),
            hops,
            ..*self
        })
    }

    /// Reads a path request from `packet`.
    ///
    /// # Errors
    ///
    /// [`PathRequestError`] if `packet` isn't a well-formed path request.
    pub fn parse(packet: &Packet<'_>) -> Result<Self, PathRequestError> {
        let is_request = packet.flags.packet_type == PacketType::Data
            && packet.flags.destination_type == DestinationType::Plain
            && packet.transport_id.is_none()
            && packet.context == 0
            && packet.destination == path_request_destination();
        if !is_request {
            return Err(PathRequestError::NotARequest);
        }
        let (wanted, rest) = packet
            .payload
            .split_first_chunk::<TRUNCATED_HASH_LEN>()
            .ok_or(PathRequestError::BadLength)?;
        let (transport_id, tag) = if rest.len() > TRUNCATED_HASH_LEN {
            let (id, tag) = rest
                .split_first_chunk::<TRUNCATED_HASH_LEN>()
                .ok_or(PathRequestError::BadLength)?;
            (Some(*id), tag)
        } else {
            (None, rest)
        };
        if tag.is_empty() || tag.len() > PATH_REQUEST_TAG_MAX {
            return Err(PathRequestError::BadLength);
        }
        let mut bytes = [0; PATH_REQUEST_TAG_MAX];
        for (to, from) in bytes.iter_mut().zip(tag) {
            *to = *from;
        }
        Ok(Self {
            destination: Destination::from_bytes(*wanted),
            transport_id,
            tag: bytes,
            tag_len: tag.len(),
            hops: packet.hops,
        })
    }

    /// The destination a path is wanted to.
    #[must_use]
    pub const fn destination(&self) -> Destination {
        self.destination
    }

    /// The requester's transport ID, if it is a transport node.
    #[must_use]
    pub const fn transport_id(&self) -> Option<TransportId> {
        self.transport_id
    }

    /// The hops the request has crossed: 0 from its sender, one more for
    /// each transport node that passed it on. Unsigned.
    #[must_use]
    pub const fn hops(&self) -> u8 {
        self.hops
    }

    /// The tag that tells this request apart from others.
    #[must_use]
    pub fn tag(&self) -> &[u8] {
        self.tag.get(..self.tag_len).unwrap_or(&self.tag)
    }

    /// The request as a packet ready to send.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(3 * TRUNCATED_HASH_LEN);
        payload.extend_from_slice(self.destination.as_bytes());
        if let Some(id) = &self.transport_id {
            payload.extend_from_slice(id);
        }
        payload.extend_from_slice(self.tag());
        let packet = Packet {
            flags: Flags {
                context_flag: false,
                propagation: Propagation::Broadcast,
                destination_type: DestinationType::Plain,
                packet_type: PacketType::Data,
            },
            hops: self.hops,
            transport_id: None,
            destination: path_request_destination(),
            context: 0,
            payload: &payload,
        };
        // At most 48 bytes of payload, far within the MTU.
        packet.encode(MTU).unwrap_or_default()
    }
}
