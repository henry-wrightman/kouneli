//! Thin wrappers over reviewed cryptography libraries (spec §9, decision
//! register D2). Every other Kouneli crate reaches cryptography only through here.
//!
//! - Hashing: SHA-256 and the 16-byte truncated hash (spec §5).
//! - MACs and key derivation: HMAC-SHA256 and HKDF-SHA256.
//! - Keys: X25519 for agreement, Ed25519 for signatures, always verified
//!   strictly (register D3).
//! - The token format (spec §9, ADR 0004): AES-256-CBC with an HMAC-SHA256
//!   that is checked in constant time before anything is decrypted.
//! - The WebSocket handshake's accept hash, SHA-1 for that alone (D81).
//!
//! Secrets are wiped from memory when dropped and never print their bytes.

mod ed25519;
mod error;
mod hash;
mod kdf;
mod mac;
mod random;
mod token;
mod websocket;
mod x25519;

pub use ed25519::{Ed25519Public, Ed25519Secret, SIGNATURE_LEN, Signature};
pub use error::CryptoError;
pub use hash::{SHA256_LEN, sha256, sha256_parts, truncated_hash};
pub use kdf::hkdf_sha256;
pub use mac::{constant_time_eq, hmac_sha256, verify_hmac_sha256};
pub use random::fill_random;
pub use token::{TOKEN_KEY_LEN, TOKEN_OVERHEAD_MIN, Token, TokenKey, decrypt_token};
pub use websocket::{SHA1_LEN, websocket_accept};
pub use x25519::{SharedKey, X25519Public, X25519Secret};
/// Bytes wiped when dropped, as secret keys are returned for storage.
pub use zeroize::Zeroizing;

/// Length in bytes of an X25519 or Ed25519 key, public or secret.
pub const KEY_LEN: usize = 32;
