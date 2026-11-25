//! The header every Kouneli-mode message to `ami.node` starts with (spec §11,
//! ADR 0013): a version byte, then a type byte. A message of an unknown
//! version or type is dropped and counted.

/// The header's length.
pub const HEADER_LEN: usize = 2;

/// The message encoding's version.
pub const MESSAGE_VERSION: u8 = 1;

/// A sender's key for a group, given to one member (ADR 0016).
pub const KEY_MESSAGE: MessageKind = MessageKind(1);

/// A member's acceptance of a sender's key (ADR 0016).
pub const KEY_ACCEPTED: MessageKind = MessageKind(2);

/// A message's type byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MessageKind(u8);

impl MessageKind {
    /// The type with this byte.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Self {
        Self(byte)
    }

    /// The byte.
    #[must_use]
    pub const fn byte(self) -> u8 {
        self.0
    }

    /// Whether version 1 defines this type: the key message and the
    /// key-accepted message (ADR 0016).
    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1 | 2)
    }
}

/// Why a message's header was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// Shorter than the header.
    Short,
    /// A version this node doesn't know.
    Version(u8),
}

/// A message's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    kind: MessageKind,
}

impl Header {
    /// A header for a message of `kind`, at this version.
    #[must_use]
    pub const fn new(kind: MessageKind) -> Self {
        Self { kind }
    }

    /// The message's type.
    #[must_use]
    pub const fn kind(&self) -> MessageKind {
        self.kind
    }

    /// The header's bytes.
    #[must_use]
    pub const fn encode(&self) -> [u8; HEADER_LEN] {
        [MESSAGE_VERSION, self.kind.0]
    }

    /// The header of `message`, and the body after it.
    ///
    /// # Errors
    ///
    /// [`HeaderError::Short`] for fewer than two bytes, and
    /// [`HeaderError::Version`] for a version other than this one.
    pub fn parse(message: &[u8]) -> Result<(Self, &[u8]), HeaderError> {
        let Some((&[version, kind], body)) = message.split_first_chunk::<HEADER_LEN>() else {
            return Err(HeaderError::Short);
        };
        if version != MESSAGE_VERSION {
            return Err(HeaderError::Version(version));
        }
        Ok((Self::new(MessageKind(kind)), body))
    }
}
