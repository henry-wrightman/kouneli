//! The WebSocket handshake's accept hash (RFC 6455 §4.2.2, ADR 0014, D81).
//!
//! SHA-1 is here for this one use and isn't exported on its own: it isn't
//! protocol crypto, and nothing else may use it. The hash only shows the
//! browser that the server read its handshake; it protects nothing.

use sha1::{Digest, Sha1};

/// Length of the accept hash in bytes, before base64.
pub const SHA1_LEN: usize = 20;

/// The GUID RFC 6455 appends to the browser's key.
const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// SHA-1 of `key`, the browser's `Sec-WebSocket-Key` as sent, and the
/// protocol's GUID. Its base64 is the `Sec-WebSocket-Accept` value.
#[must_use]
pub fn websocket_accept(key: &[u8]) -> [u8; SHA1_LEN] {
    let mut hasher = Sha1::new();
    hasher.update(key);
    hasher.update(GUID);
    hasher.finalize().into()
}
