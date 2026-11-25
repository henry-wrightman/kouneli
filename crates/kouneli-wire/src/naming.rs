//! Name hashes and destination hashes (spec §5, ADR 0004). The name hash
//! length is inferred from the announce size; both hash inputs are *observe*
//! until the interop rig confirms them.

use kouneli_crypto::{SHA256_LEN, sha256, sha256_parts};
use kouneli_types::{Aspect, Destination, IdentityHash, TRUNCATED_HASH_LEN};

/// Length of a name hash in bytes (ADR 0004, inferred from the announce size;
/// *observe*).
pub const NAME_HASH_LEN: usize = 10;

/// The hash of an application name with aspects, as announces carry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NameHash([u8; NAME_HASH_LEN]);

impl NameHash {
    /// The first 10 bytes of SHA-256 of the dotted name.
    #[must_use]
    pub fn of(aspect: &Aspect) -> Self {
        Self(first(&sha256(aspect.as_str().as_bytes())))
    }

    /// Wraps name hash bytes, such as ones read from an announce.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; NAME_HASH_LEN]) -> Self {
        Self(bytes)
    }

    /// Borrows the bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; NAME_HASH_LEN] {
        &self.0
    }
}

/// The destination for a name and an identity: the truncated hash of the
/// name hash followed by the identity hash. An announce for this destination
/// must carry that name hash and that identity's keys (§8).
#[must_use]
pub fn destination_hash(name: &NameHash, identity: &IdentityHash) -> Destination {
    let full = sha256_parts(&[name.as_bytes(), identity.as_bytes()]);
    Destination::from_bytes(first::<TRUNCATED_HASH_LEN>(&full))
}

/// The destination for a name with no identity, such as the one path
/// requests go to: the truncated hash of the name hash alone (*observe*).
#[must_use]
pub fn plain_destination_hash(name: &NameHash) -> Destination {
    Destination::from_bytes(first::<TRUNCATED_HASH_LEN>(&sha256(name.as_bytes())))
}

/// The first `N` bytes of a SHA-256 hash.
fn first<const N: usize>(full: &[u8; SHA256_LEN]) -> [u8; N] {
    let mut out = [0u8; N];
    for (dst, src) in out.iter_mut().zip(full) {
        *dst = *src;
    }
    out
}
