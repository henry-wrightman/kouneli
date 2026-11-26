//! Why a cryptographic operation failed.

use core::fmt;

/// Why a cryptographic operation failed. Messages carry no detail about
/// secret data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CryptoError {
    /// The operating system's random number generator failed.
    Random,
    /// An output was asked for at a length the algorithm can't produce.
    InvalidLength,
    /// The bytes are not a valid public key.
    InvalidKey,
    /// The peer's X25519 key has low order, so the shared secret would be
    /// predictable.
    LowOrderPoint,
    /// The signature doesn't verify under strict rules.
    BadSignature,
    /// The MAC doesn't match.
    BadMac,
    /// A token failed to decrypt. Deliberately says nothing about why, so it
    /// can't be used to probe the MAC or the padding.
    Decrypt,
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Random => "the random number generator failed",
            Self::InvalidLength => "requested output length is not supported",
            Self::InvalidKey => "not a valid public key",
            Self::LowOrderPoint => "the peer key has low order",
            Self::BadSignature => "signature verification failed",
            Self::BadMac => "MAC verification failed",
            Self::Decrypt => "decryption failed",
        })
    }
}

impl std::error::Error for CryptoError {}
