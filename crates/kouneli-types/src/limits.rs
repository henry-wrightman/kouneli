//! Packet sizes (spec §6, ADR 0004) and the hard caps on every table and
//! queue (spec §2, invariant RES-1).
//!
//! The caps are *provisional* starting values (decision register D8). A node's
//! configuration may lower one but never raise it above the value here.

/// Largest packet on the wire, in bytes.
pub const MTU: usize = 500;

/// Largest payload of a plain packet, in bytes.
pub const PLAIN_MDU: usize = 464;

/// Largest payload of an encrypted single packet, in bytes: what
/// `max_payload` reports for a destination reached with single packets.
/// Links carry more (ADR 0004).
pub const ENCRYPTED_MDU: usize = 383;

/// Largest plaintext in one packet on an open link, in bytes: the most whose
/// token fits a plain payload (a 16-byte IV, whole padded blocks and a 32-byte
/// MAC). ADR 0004 infers about 415; the interop rig confirms it (*observe*).
pub const LINK_MDU: usize = 415;

/// Largest message on an open link, in bytes: [`LINK_MDU`] less the 6-byte
/// envelope that numbers it (decision register D24). An application message
/// gets one byte less, for its frame (D26).
pub const CHANNEL_MDU: usize = 409;

/// Most hops a path may have (spec §8).
pub const MAX_HOPS: u8 = 128;

/// Share of each interface's bandwidth that announcements may use, in parts
/// per million (spec §8: 2%, *provisional*).
pub const ANNOUNCE_BANDWIDTH_PPM: u32 = 20_000;

/// Entries in the path table.
pub const PATH_TABLE_MAX: usize = 16_384;

/// Identities whose public keys a node remembers.
pub const KNOWN_IDENTITIES_MAX: usize = 16_384;

/// Entries in the announce cache.
pub const ANNOUNCE_CACHE_MAX: usize = 16_384;

/// Packet hashes kept to suppress duplicates. The oldest is evicted first.
pub const SEEN_PACKETS_MAX: usize = 65_536;

/// Path requests waiting for an answer.
pub const PENDING_PATH_REQUESTS_MAX: usize = 1_024;

/// Open links.
pub const LINK_TABLE_MAX: usize = 1_024;

/// Relayed announces waiting per interface.
pub const ANNOUNCE_QUEUE_MAX: usize = 64;

/// Interfaces with admission state on one node.
pub const INTERFACES_MAX: usize = 256;

/// Identities with announce rate-limit state. The least recently used is
/// evicted first.
pub const RATE_LIMIT_ENTRIES_MAX: usize = 16_384;

/// Messages waiting to be sent, per priority class.
pub const OUTBOUND_QUEUE_PER_CLASS: usize = 256;

/// Default capacity of one inbound stream, in messages (spec §12).
pub const INBOUND_STREAM_DEFAULT: usize = 256;

/// Bytes queued across all inbound streams: 8 MiB.
pub const INBOUND_TOTAL_BYTES_MAX: usize = 8_388_608;

/// Incoming chunked transfers in progress from one peer.
pub const TRANSFERS_PER_PEER_MAX: usize = 4;

/// Incoming chunked transfers in progress in all. A place costs little
/// until data arrives, since [`TRANSFER_TOTAL_BYTES_MAX`] bounds memory, so
/// there are enough that holding them all takes many links (ADR 0020).
pub const TRANSFERS_TOTAL_MAX: usize = 128;

/// Chunked transfers this node holds to send, waiting or in progress, in
/// all (spec §12).
pub const TRANSFERS_SENDING_MAX: usize = 32;

/// Size of one incoming chunked transfer: 8 MiB. A larger one is refused
/// before anything is allocated.
pub const TRANSFER_BYTES_MAX: usize = 8_388_608;

/// The largest payload an application may send as one chunked transfer: a
/// transfer less the class byte it opens with (spec §12, D29, D137).
pub const TRANSFER_PAYLOAD_MAX: usize = TRANSFER_BYTES_MAX - 1;

/// Bytes held for incoming chunked transfers from one peer: 8 MiB, so no one
/// peer can hold the whole budget (decision register D26).
pub const TRANSFER_PEER_BYTES_MAX: usize = 8_388_608;

/// Bytes held for incoming chunked transfers in all: 32 MiB.
pub const TRANSFER_TOTAL_BYTES_MAX: usize = 33_554_432;

/// Members a group may have, each counted once (spec §12, ADR 0011).
pub const GROUP_MEMBERS_MAX: usize = 64;

/// Groups a node holds at once (spec §12, ADR 0011).
pub const GROUPS_MAX: usize = 16;

/// The longest a send may ask to be held: seven days (spec §12, ADR 0012).
pub const HOLD_MAX: core::time::Duration = core::time::Duration::from_secs(7 * 24 * 60 * 60);

/// Bytes of application data a destination's announce carries at most
/// (spec §12, ADR 0018).
pub const ANNOUNCE_DATA_MAX: usize = 256;

/// Aspects a node holds announce data for at once (spec §12, ADR 0018).
pub const ANNOUNCE_DATA_ASPECTS_MAX: usize = 16;

/// Announces an announce stream holds (spec §12, ADR 0018).
pub const ANNOUNCE_STREAM_CAPACITY: usize = 256;

/// Announce streams a node has at once (spec §12, ADR 0018).
pub const ANNOUNCE_STREAMS_MAX: usize = 16;

/// Destinations whose last delivered announce a node remembers (spec §12,
/// ADR 0018).
pub const ANNOUNCE_DESTINATIONS_REMEMBERED: usize = 4_096;

// Checked when the crate builds, so a bad edit can't compile.
const _: () = assert!(ENCRYPTED_MDU < PLAIN_MDU && PLAIN_MDU < MTU);
const _: () = assert!(ENCRYPTED_MDU < LINK_MDU && LINK_MDU < PLAIN_MDU);
const _: () = assert!(CHANNEL_MDU + 6 == LINK_MDU);
const _: () = assert!(TRANSFERS_PER_PEER_MAX <= TRANSFERS_TOTAL_MAX);
const _: () = assert!(TRANSFERS_PER_PEER_MAX <= TRANSFERS_SENDING_MAX);
const _: () = assert!(TRANSFER_BYTES_MAX <= TRANSFER_PEER_BYTES_MAX);
const _: () = assert!(TRANSFER_PEER_BYTES_MAX <= TRANSFER_TOTAL_BYTES_MAX);
