//! Why delivery failed.

use core::fmt;

use kouneli_crypto::CryptoError;

/// Why sealing, opening or proving failed. Decryption failures carry no
/// detail, so they can't be used to probe the keys or the format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkError {
    /// The plaintext is larger than one encrypted packet holds. Kouneli never
    /// splits it silently (invariant API-1).
    TooLarge {
        /// The most plaintext one encrypted packet holds.
        max: usize,
    },
    /// The operating system's random number generator failed.
    Random,
    /// A peer's encryption key can't be used: it has low order.
    InvalidKey,
    /// The payload couldn't be decrypted, for whatever reason.
    Decrypt,
    /// The bytes aren't a well-formed proof, or the packet isn't the one
    /// this step of the link expects.
    Malformed,
    /// The proof doesn't verify for that packet and signer.
    BadProof,
    /// The link is still waiting for its handshake to finish.
    NotEstablished,
    /// The link already has as many messages outstanding as its window
    /// allows. Send again after an acknowledgement.
    WindowFull,
    /// The link has sent every sequence number it can. Open a new link.
    Exhausted,
    /// A message went unacknowledged after every try: the link has failed.
    Unacknowledged,
    /// The link table holds no link with that ID.
    NoLink,
    /// The link table has no room for another link.
    TableFull,
    /// A cryptographic step failed in a way it shouldn't, such as key
    /// derivation refusing a fixed length.
    Internal,
}

impl From<CryptoError> for LinkError {
    fn from(error: CryptoError) -> Self {
        match error {
            CryptoError::Random => Self::Random,
            _ => Self::Internal,
        }
    }
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { max } => write!(
                f,
                "plaintext is larger than {max} bytes; use chunked transfer"
            ),
            Self::Random => f.write_str("the random number generator failed"),
            Self::InvalidKey => f.write_str("a peer's encryption key is invalid"),
            Self::Decrypt => f.write_str("could not decrypt the payload"),
            Self::Malformed => f.write_str("malformed proof or unexpected packet"),
            Self::BadProof => f.write_str("proof doesn't verify"),
            Self::NotEstablished => f.write_str("the link is not established yet"),
            Self::WindowFull => f.write_str("the link's send window is full"),
            Self::Exhausted => f.write_str("the link has used up its sequence numbers"),
            Self::NoLink => f.write_str("no such link"),
            Self::TableFull => f.write_str("the link table is full"),
            Self::Unacknowledged => f.write_str("a message went unacknowledged; the link failed"),
            Self::Internal => f.write_str("an internal cryptographic step failed"),
        }
    }
}

impl std::error::Error for LinkError {}
