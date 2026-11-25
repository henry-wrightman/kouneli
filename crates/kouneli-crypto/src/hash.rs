//! SHA-256 and the 16-byte truncated hash (spec §5, ADR 0004).

use kouneli_types::TRUNCATED_HASH_LEN;
use sha2::{Digest, Sha256};

/// Length of a SHA-256 hash in bytes.
pub const SHA256_LEN: usize = 32;

/// SHA-256 of `data`.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; SHA256_LEN] {
    Sha256::digest(data).into()
}

/// SHA-256 of the concatenation of `parts`, without copying them together.
#[must_use]
pub fn sha256_parts(parts: &[&[u8]]) -> [u8; SHA256_LEN] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// The first 16 bytes of SHA-256 of `data`: the length of identity hashes and
/// destination addresses.
#[must_use]
pub fn truncated_hash(data: &[u8]) -> [u8; TRUNCATED_HASH_LEN] {
    let full = sha256(data);
    let mut out = [0u8; TRUNCATED_HASH_LEN];
    for (dst, src) in out.iter_mut().zip(full) {
        *dst = src;
    }
    out
}
