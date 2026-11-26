//! Why a send failed (spec §12).

use core::fmt;

use crate::Priority;

/// Why a send failed (spec §12).
///
/// Not `Copy`, so a later variant may carry owned data without breaking callers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SendError {
    /// The payload is larger than `max`: the destination's `max_payload`, or
    /// for a group send the smallest limit among its members. Kouneli never splits
    /// a payload silently; ask for chunked transfer instead.
    PayloadTooLarge {
        /// Largest payload the destination accepts, in bytes.
        max: usize,
    },
    /// No path to the destination is known yet. Retrying after path discovery
    /// may succeed.
    NoPath,
    /// The outbound queue for this class is full.
    QueueFull {
        /// The class whose queue is full.
        class: Priority,
    },
    /// A rate limit applies (spec §13).
    RateLimited,
    /// No allowed interface can carry it (spec §7, §13).
    NotPermitted,
    /// The node is shutting down.
    Closed,
    /// This node doesn't offer the operation yet. Retrying won't help.
    Unsupported,
    /// No group with this id is defined on this node.
    UnknownGroup,
    /// The node holds as many messages as it may, for this destination or
    /// in all. Retrying later may succeed.
    HoldFull,
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooLarge { max } => write!(
                f,
                "payload is larger than {max} bytes; ask for chunked transfer"
            ),
            Self::NoPath => f.write_str("no path to the destination is known yet"),
            Self::QueueFull { class } => write!(f, "the outbound {class} queue is full"),
            Self::RateLimited => f.write_str("a rate limit applies"),
            Self::NotPermitted => f.write_str("no allowed interface can carry it"),
            Self::Closed => f.write_str("the node is shutting down"),
            Self::Unsupported => f.write_str("this node doesn't offer the operation yet"),
            Self::UnknownGroup => f.write_str("no group with this id is defined here"),
            Self::HoldFull => f.write_str("the node holds as many messages as it may; try later"),
        }
    }
}

impl std::error::Error for SendError {}

/// Why a group couldn't be defined (spec §12).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GroupError {
    /// The list has no members.
    Empty,
    /// The list has more distinct members than a group may.
    TooManyMembers {
        /// Members a group may have.
        max: usize,
    },
    /// The node already holds as many groups as it may.
    TooManyGroups {
        /// Groups a node may hold.
        max: usize,
    },
    /// The node is shutting down.
    Closed,
}

impl fmt::Display for GroupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a group needs at least one member"),
            Self::TooManyMembers { max } => write!(f, "a group has at most {max} members"),
            Self::TooManyGroups { max } => write!(f, "a node holds at most {max} groups"),
            Self::Closed => f.write_str("the node is shutting down"),
        }
    }
}

impl std::error::Error for GroupError {}
