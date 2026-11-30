//! Packet encoding and strict parsing for each wire mode (spec §6).
//!
//! In compatibility mode packets follow the pinned reference's format (ADR
//! 0004): a flags byte, a hop count, an optional transport ID, the destination,
//! a context byte and the payload. Parsing is zero-copy, rejects input above
//! the interface's limit before reading it, and rejects flags Kouneli doesn't
//! support or that don't fit together. Encoding a parsed packet reproduces its
//! bytes exactly.
//!
//! A [`Packet`] is only the envelope. Its payload is untrusted until a typed
//! parser for that payload accepts it: those parsers reject trailing bytes,
//! and announces must pass verification before routing sees them (§8).

mod access;
mod announce;
mod emission;
mod flags;
mod hash;
mod identity;
mod naming;
mod packet;
mod path_request;

pub use access::{ACCESS_CODE_MAX, ACCESS_FLAG, AccessCode, AccessCodeError, AccessError};
pub use announce::{
    ANNOUNCE_MIN_LEN, Announce, AnnounceError, RANDOM_HASH_LEN, RATCHET_LEN, SignedAnnounce,
    VerifiedAnnounce, sign_announce,
};
pub use emission::{EMISSION_RANDOM_LEN, EMISSION_TIME_MAX, emission_time, random_hash_at};
pub use flags::{DestinationType, Flags, PacketType, Propagation};
pub use hash::packet_hash;
pub use identity::{IdentityKeys, IdentityPublic, PUBLIC_KEY_LEN, SECRET_KEY_LEN};
pub use naming::{NAME_HASH_LEN, NameHash, destination_hash, plain_destination_hash};
pub use packet::{
    HEADER_1_LEN, HEADER_2_LEN, MAX_PAYLOAD, Packet, ParseError, TransportId, WireError,
};
pub use path_request::{
    CONTEXT_PATH_RESPONSE, PATH_REQUEST_NAME, PATH_REQUEST_TAG_MAX, PathRequest, PathRequestError,
    path_request_destination,
};
