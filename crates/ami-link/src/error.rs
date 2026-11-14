//! Why delivery failed.

use core::fmt;

use ami_crypto::CryptoError;

/// Why sealing, opening or proving failed. Decryption failures carry no
/// detail, so they can't be used to probe the keys or the format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkError {
    /// The plaintext is larger than one encrypted packet holds. Ami never
    /// splits it silently (invariant API-1).
    TooLarge {
        /// The most plaintext one encrypted packet holds.
        max: usize,
    },
    /// The operating system's random number generator failed.
    Random,
    /// The recipient's encryption key can't be used: it has low order.
    InvalidKey,
    /// The payload couldn't be decrypted, for whatever reason.
    Decrypt,
    /// The bytes aren't a well-formed proof.
    Malformed,
    /// The proof doesn't verify for that packet and signer.
    BadProof,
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
                "plaintext is larger than {max} bytes; use a link or chunked transfer"
            ),
            Self::Random => f.write_str("the random number generator failed"),
            Self::InvalidKey => f.write_str("the recipient's encryption key is invalid"),
            Self::Decrypt => f.write_str("could not decrypt the payload"),
            Self::Malformed => f.write_str("malformed delivery proof"),
            Self::BadProof => f.write_str("delivery proof doesn't verify"),
            Self::Internal => f.write_str("an internal cryptographic step failed"),
        }
    }
}

impl std::error::Error for LinkError {}
