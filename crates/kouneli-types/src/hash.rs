//! Fixed-size hashes and addresses (spec §5, §6). They are byte arrays, never
//! strings, and print as lowercase hex.

use core::fmt;

/// Length in bytes of an identity hash, destination address or group ID: a
/// SHA-256 hash truncated to 128 bits (ADR 0004).
pub const TRUNCATED_HASH_LEN: usize = 16;

fn write_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    bytes.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
}

macro_rules! truncated_hash_impls {
    ($name:ident) => {
        impl $name {
            /// Wraps hash bytes computed elsewhere.
            #[must_use]
            pub const fn from_bytes(bytes: [u8; TRUNCATED_HASH_LEN]) -> Self {
                Self(bytes)
            }

            /// Borrows the hash bytes.
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; TRUNCATED_HASH_LEN] {
                &self.0
            }

            /// Copies out the hash bytes.
            #[must_use]
            pub const fn to_bytes(self) -> [u8; TRUNCATED_HASH_LEN] {
                self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "("))?;
                write_hex(f, &self.0)?;
                f.write_str(")")
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write_hex(f, &self.0)
            }
        }
    };
}

/// Hash of a node's public keys (spec §5). It names the node on every
/// interface (invariant ID-1).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IdentityHash([u8; TRUNCATED_HASH_LEN]);

/// Address of a destination: the truncated hash of an identity and an
/// application name with aspects (spec §5). Addresses don't encode location.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Destination([u8; TRUNCATED_HASH_LEN]);

/// Identifier of a group: a fixed membership list, such as an Ithrane zone's
/// validators (spec §11, §12). `kouneli-core`'s `group_id` derives it from the
/// members' destinations, the same on every node.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupId([u8; TRUNCATED_HASH_LEN]);

truncated_hash_impls!(IdentityHash);
truncated_hash_impls!(Destination);
truncated_hash_impls!(GroupId);
