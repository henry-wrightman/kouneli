//! Random bytes from the operating system.

use crate::CryptoError;

/// Fills `buf` with random bytes from the operating system.
///
/// # Errors
///
/// [`CryptoError::Random`] if the operating system can't supply them. Callers
/// must not fall back to anything weaker.
pub fn fill_random(buf: &mut [u8]) -> Result<(), CryptoError> {
    getrandom::getrandom(buf).map_err(|_| CryptoError::Random)
}
