//! Why a frame or transfer was refused.

use core::fmt;

use crate::Frame;

/// Why a frame was refused or a transfer dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransferError {
    /// The bytes aren't a frame.
    Malformed,
    /// The payload is larger than allowed. Kouneli never truncates or splits it
    /// silently (invariant API-1).
    TooLarge {
        /// The most allowed.
        max: usize,
    },
    /// Too many transfers are in progress, from this peer or in all.
    TooMany,
    /// Too many bytes are already reserved, by this peer or in all, or the
    /// memory couldn't be had.
    NoRoom,
    /// No transfer in progress has that ID.
    Unknown,
    /// A chunk would take the transfer past its stated size.
    Overrun,
    /// The reassembled payload doesn't match its hash.
    Corrupt,
    /// The transfer ID was already used: a peer's IDs must increase.
    Duplicate,
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed => f.write_str("malformed transfer frame"),
            Self::TooLarge { max } => write!(f, "payload is larger than {max} bytes"),
            Self::TooMany => f.write_str("too many transfers in progress"),
            Self::NoRoom => f.write_str("no room left for that transfer"),
            Self::Unknown => f.write_str("unknown transfer"),
            Self::Overrun => f.write_str("chunk carries more than the transfer's stated size"),
            Self::Corrupt => f.write_str("transfer doesn't match its hash"),
            Self::Duplicate => f.write_str("that transfer ID was already used"),
        }
    }
}

impl std::error::Error for TransferError {}

/// A frame the receiver refused, and the transfer it named, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The transfer refused or dropped, if the frame named one.
    pub id: Option<u32>,
    /// Why.
    pub reason: TransferError,
}

impl Refused {
    pub(crate) const fn new(id: Option<u32>, reason: TransferError) -> Self {
        Self { id, reason }
    }

    /// The refusal to send back, so the sender stops: for any frame that
    /// named a transfer.
    #[must_use]
    pub fn reply(&self) -> Option<Vec<u8>> {
        self.id.and_then(|id| Frame::Refuse { id }.encode().ok())
    }
}
