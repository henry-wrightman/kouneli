//! Length checks that need no key (spec §2). They're cheap, so they run
//! before any key operation.

use kouneli_crypto::TOKEN_OVERHEAD_MIN;
use kouneli_types::limits::PLAIN_MDU;

/// AES block size: a token's ciphertext is a whole number of these.
const BLOCK_LEN: usize = 16;

/// Whether a payload of `len` bytes could be `prefix` bytes followed by a
/// token: within the plain payload limit, at least an empty token long, and
/// a whole number of blocks after the prefix and the token's fixed parts.
pub(crate) fn is_token_shape(len: usize, prefix: usize) -> bool {
    let min = prefix.saturating_add(TOKEN_OVERHEAD_MIN);
    if !(min..=PLAIN_MDU).contains(&len) {
        return false;
    }
    let fixed = min.saturating_sub(BLOCK_LEN);
    len.checked_sub(fixed)
        .and_then(|ciphertext| ciphertext.checked_rem(BLOCK_LEN))
        == Some(0)
}
