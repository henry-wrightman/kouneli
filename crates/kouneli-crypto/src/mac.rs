//! HMAC-SHA256 and constant-time comparison (spec §9).

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::{CryptoError, SHA256_LEN};

type HmacSha256 = Hmac<Sha256>;

/// HMAC-SHA256 of `data` under `key`.
///
/// # Errors
///
/// [`CryptoError::InvalidLength`] if the library rejects the key. HMAC accepts
/// keys of any length, so this isn't expected.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; SHA256_LEN], CryptoError> {
    let mut mac = HmacSha256::new_from_slice(key).map_err(|_| CryptoError::InvalidLength)?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().into())
}

/// Checks `tag` against HMAC-SHA256 of `data` under `key`, in constant time.
///
/// # Errors
///
/// [`CryptoError::BadMac`] if the tag is wrong or has the wrong length.
pub fn verify_hmac_sha256(key: &[u8], data: &[u8], tag: &[u8]) -> Result<(), CryptoError> {
    let mut mac = HmacSha256::new_from_slice(key).map_err(|_| CryptoError::BadMac)?;
    mac.update(data);
    mac.verify_slice(tag).map_err(|_| CryptoError::BadMac)
}

/// Whether `a` and `b` are equal, taking the same time whatever their contents.
/// Their lengths are not secret.
#[must_use]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    bool::from(a.ct_eq(b))
}
