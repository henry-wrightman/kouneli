//! What the link table reports: packets to send, and what happened to
//! links.

use crate::{LinkId, LinkPacket};

/// What the table asks the caller to do: packets to send and things that
/// happened.
#[derive(Debug, Default)]
pub struct Output {
    /// Packets to send, in order.
    pub send: Vec<LinkPacket>,
    /// What happened to links.
    pub events: Vec<LinkEvent>,
}

/// Something that happened to a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkEvent {
    /// The link can carry messages.
    Established(LinkId),
    /// Messages arrived, in order.
    Messages(LinkId, Vec<Vec<u8>>),
    /// The peer acknowledged the message with this sequence number, which
    /// [`crate::LinkTable::next_sequence`] gave before it was sent (D61).
    Acknowledged(LinkId, u32),
    /// The link is gone from the table.
    Closed(LinkId, CloseReason),
}

/// Why a link closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The peer closed it.
    Remote,
    /// The handshake didn't finish in time, the peer went quiet, or it left
    /// a gap in its messages too long.
    Timeout,
    /// A message ran out of tries.
    Unacknowledged,
    /// Sealing failed here, such as the random number generator failing.
    Failed,
}

impl Output {
    pub(super) fn sending(packet: LinkPacket) -> Self {
        Self {
            send: vec![packet],
            events: Vec::new(),
        }
    }
}
