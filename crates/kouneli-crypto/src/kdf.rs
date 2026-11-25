//! HKDF-SHA256 key derivation (spec §9).

use hkdf::Hkdf;
use sha2::Sha256;

use crate::CryptoError;

/// Fills `out` with HKDF-SHA256 output from `ikm`, `salt` and `info`.
///
/// # Errors
///
/// [`CryptoError::InvalidLength`] if `out` is longer than HKDF-SHA256 can
/// produce (255 × 32 bytes).
pub fn hkdf_sha256(
    ikm: &[u8],
    salt: Option<&[u8]>,
    info: &[u8],
    out: &mut [u8],
) -> Result<(), CryptoError> {
    Hkdf::<Sha256>::new(salt, ikm)
        .expand(info, out)
        .map_err(|_| CryptoError::InvalidLength)
}
