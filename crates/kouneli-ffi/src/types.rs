//! The section 12 values as UniFFI records, enums and errors (ADR 0006).
//! Hashes cross as 16-byte arrays, checked for length on the way in.

use std::fmt;

use kouneli_core::{
    Aspect, Delivery, Destination, GroupError, GroupId, IdentityHash, InboundMessage, LinkQuality,
    Priority, SendError,
};

/// Why a call other than a send failed.
#[derive(Debug, uniffi::Error)]
#[non_exhaustive]
pub enum KouneliError {
    /// An argument was malformed: a hash of the wrong length, an aspect
    /// name, or a socket address.
    InvalidInput { reason: String },
    /// The data directory's keys or emission-time file failed their checks
    /// or couldn't be read or written (D10, D58).
    DataDirectory { reason: String },
    /// Starting the node, binding or opening an interface failed.
    Io { reason: String },
    /// The link or the node has closed.
    Closed,
    /// A group would have more distinct members than `max`.
    TooManyMembers { max: u64 },
    /// The node already holds `max` groups.
    TooManyGroups { max: u64 },
}

impl fmt::Display for KouneliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput { reason } => write!(f, "invalid input: {reason}"),
            Self::DataDirectory { reason } => write!(f, "data directory: {reason}"),
            Self::Io { reason } => write!(f, "I/O: {reason}"),
            Self::Closed => f.write_str("closed"),
            Self::TooManyMembers { max } => write!(f, "a group has at most {max} members"),
            Self::TooManyGroups { max } => write!(f, "a node holds at most {max} groups"),
        }
    }
}

impl std::error::Error for KouneliError {}

impl KouneliError {
    pub(crate) fn invalid(reason: impl fmt::Debug) -> Self {
        Self::InvalidInput {
            reason: format!("{reason:?}"),
        }
    }
}

/// Why a send failed: spec §12's `SendError`, and a destination of the
/// wrong length. `QueueFull`'s `class` is `priority`, which Kotlin allows.
#[derive(Debug, PartialEq, Eq, uniffi::Error)]
#[non_exhaustive]
pub enum KouneliSendError {
    PayloadTooLarge {
        max: u64,
    },
    NoPath,
    QueueFull {
        priority: KouneliPriority,
    },
    RateLimited,
    NotPermitted,
    Closed,
    Unsupported,
    /// The destination or group wasn't 16 bytes.
    InvalidDestination,
    /// No group with this id is defined on the node.
    UnknownGroup,
    /// The node holds as many messages as it may; try later.
    HoldFull,
}

impl fmt::Display for KouneliSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for KouneliSendError {}

impl From<SendError> for KouneliSendError {
    fn from(error: SendError) -> Self {
        match error {
            SendError::PayloadTooLarge { max } => Self::PayloadTooLarge {
                max: u64::try_from(max).unwrap_or(u64::MAX),
            },
            SendError::NoPath => Self::NoPath,
            SendError::QueueFull { class } => Self::QueueFull {
                priority: class.into(),
            },
            SendError::RateLimited => Self::RateLimited,
            SendError::NotPermitted => Self::NotPermitted,
            SendError::Closed => Self::Closed,
            SendError::UnknownGroup => Self::UnknownGroup,
            SendError::HoldFull => Self::HoldFull,
            // A new case is a §12 change; until the bindings learn it, the
            // caller is told retrying won't help.
            _ => Self::Unsupported,
        }
    }
}

impl From<GroupError> for KouneliError {
    fn from(error: GroupError) -> Self {
        let wide = |max: usize| u64::try_from(max).unwrap_or(u64::MAX);
        match error {
            GroupError::Closed => Self::Closed,
            GroupError::TooManyMembers { max } => Self::TooManyMembers { max: wide(max) },
            GroupError::TooManyGroups { max } => Self::TooManyGroups { max: wide(max) },
            GroupError::Empty => Self::InvalidInput {
                reason: error.to_string(),
            },
            // A case added later is a §12 change; its text says what it is.
            _ => Self::InvalidInput {
                reason: error.to_string(),
            },
        }
    }
}

/// Spec §11's priority classes, highest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum KouneliPriority {
    Control,
    Consensus,
    Payment,
    Sync,
    Bulk,
}

impl From<KouneliPriority> for Priority {
    fn from(class: KouneliPriority) -> Self {
        match class {
            KouneliPriority::Control => Self::Control,
            KouneliPriority::Consensus => Self::Consensus,
            KouneliPriority::Payment => Self::Payment,
            KouneliPriority::Sync => Self::Sync,
            KouneliPriority::Bulk => Self::Bulk,
        }
    }
}

impl From<Priority> for KouneliPriority {
    fn from(class: Priority) -> Self {
        match class {
            Priority::Control => Self::Control,
            Priority::Consensus => Self::Consensus,
            Priority::Payment => Self::Payment,
            Priority::Sync => Self::Sync,
            // Bulk, and any class added later, which is a §12 change.
            _ => Self::Bulk,
        }
    }
}

/// What became of a sent message (spec §12's `Delivery`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum KouneliDelivery {
    Pending,
    Delivered,
    Unconfirmed,
}

impl From<Delivery> for KouneliDelivery {
    fn from(delivery: Delivery) -> Self {
        match delivery {
            Delivery::Pending => Self::Pending,
            Delivery::Delivered => Self::Delivered,
            // Unconfirmed, and any state added later: it promises least.
            _ => Self::Unconfirmed,
        }
    }
}

/// A message from an inbound stream.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KouneliMessage {
    /// The sender's identity hash, when Kouneli has authenticated it.
    pub from: Option<Vec<u8>>,
    /// Spec §12's `class`, which Kotlin reserves.
    pub priority: KouneliPriority,
    pub payload: Vec<u8>,
}

impl From<InboundMessage> for KouneliMessage {
    fn from(message: InboundMessage) -> Self {
        Self {
            from: message.from.map(|id| id.as_bytes().to_vec()),
            priority: message.class.into(),
            payload: message.payload.to_vec(),
        }
    }
}

/// A peer's link quality (spec §12's `LinkQuality`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KouneliLinkQuality {
    pub loss_ppm: u32,
    pub rtt_us: u64,
    pub capacity_bps: Option<u64>,
}

impl From<LinkQuality> for KouneliLinkQuality {
    fn from(quality: LinkQuality) -> Self {
        Self {
            loss_ppm: quality.loss_ppm,
            rtt_us: quality.rtt_us,
            capacity_bps: quality.capacity_bps,
        }
    }
}

fn hash(bytes: &[u8]) -> Option<[u8; 16]> {
    bytes.try_into().ok()
}

pub(crate) fn destination(bytes: &[u8]) -> Option<Destination> {
    hash(bytes).map(Destination::from_bytes)
}

pub(crate) fn group(bytes: &[u8]) -> Option<GroupId> {
    hash(bytes).map(GroupId::from_bytes)
}

pub(crate) fn identity(bytes: &[u8]) -> Result<IdentityHash, KouneliError> {
    hash(bytes)
        .map(IdentityHash::from_bytes)
        .ok_or_else(|| KouneliError::invalid("an identity hash is 16 bytes"))
}

pub(crate) fn aspect(name: &str) -> Result<Aspect, KouneliError> {
    Aspect::new(name).map_err(KouneliError::invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASSES: [KouneliPriority; 5] = [
        KouneliPriority::Control,
        KouneliPriority::Consensus,
        KouneliPriority::Payment,
        KouneliPriority::Sync,
        KouneliPriority::Bulk,
    ];

    #[test]
    fn every_class_crosses_both_ways_unchanged() {
        for class in CLASSES {
            assert_eq!(KouneliPriority::from(Priority::from(class)), class);
        }
        let ranks = CLASSES.map(|class| Priority::from(class).rank());
        assert!(ranks.is_sorted(), "highest first, as spec §11 orders them");
    }

    #[test]
    fn every_send_error_keeps_its_case_and_fields() {
        let cases = [
            (
                SendError::PayloadTooLarge { max: 383 },
                KouneliSendError::PayloadTooLarge { max: 383 },
            ),
            (SendError::NoPath, KouneliSendError::NoPath),
            (
                SendError::QueueFull {
                    class: Priority::Sync,
                },
                KouneliSendError::QueueFull {
                    priority: KouneliPriority::Sync,
                },
            ),
            (SendError::RateLimited, KouneliSendError::RateLimited),
            (SendError::NotPermitted, KouneliSendError::NotPermitted),
            (SendError::Closed, KouneliSendError::Closed),
            (SendError::Unsupported, KouneliSendError::Unsupported),
            (SendError::UnknownGroup, KouneliSendError::UnknownGroup),
            (SendError::HoldFull, KouneliSendError::HoldFull),
        ];
        for (error, expected) in cases {
            assert_eq!(KouneliSendError::from(error), expected);
        }
    }

    #[test]
    fn every_delivery_crosses_unchanged() {
        assert_eq!(
            KouneliDelivery::from(Delivery::Pending),
            KouneliDelivery::Pending
        );
        assert_eq!(
            KouneliDelivery::from(Delivery::Delivered),
            KouneliDelivery::Delivered
        );
        assert_eq!(
            KouneliDelivery::from(Delivery::Unconfirmed),
            KouneliDelivery::Unconfirmed
        );
    }

    #[test]
    fn hashes_must_be_sixteen_bytes() {
        assert!(destination(&[7; 16]).is_some_and(|d| d.to_bytes() == [7; 16]));
        assert!(destination(&[7; 15]).is_none() && destination(&[7; 17]).is_none());
        assert!(group(&[1; 16]).is_some() && group(&[]).is_none());
        assert!(identity(&[2; 16]).is_ok() && identity(&[2; 4]).is_err());
    }
}
