//! An announce's emission time (spec §8, invariant ROUTE-2, ADR 0004): the
//! last 5 bytes of its random hash, Unix seconds as a big-endian number. The
//! pinned reference takes a new announce for a destination only when this
//! is later than any it has seen, and so does Kouneli.

use crate::announce::RANDOM_HASH_LEN;

/// Length of the random bytes that come before the emission time.
pub const EMISSION_RANDOM_LEN: usize = 5;

/// The largest emission time 5 bytes hold.
pub const EMISSION_TIME_MAX: u64 = (1 << 40) - 1;

/// The emission time in `random_hash`.
#[must_use]
pub fn emission_time(random_hash: &[u8; RANDOM_HASH_LEN]) -> u64 {
    let mut be = [0_u8; 8];
    if let (Some(to), Some(from)) = (be.last_chunk_mut::<5>(), random_hash.last_chunk::<5>()) {
        *to = *from;
    }
    u64::from_be_bytes(be)
}

/// A random hash of `random`, then `time` in 5 bytes, or `None` if `time`
/// is over [`EMISSION_TIME_MAX`].
#[must_use]
pub fn random_hash_at(
    random: [u8; EMISSION_RANDOM_LEN],
    time: u64,
) -> Option<[u8; RANDOM_HASH_LEN]> {
    if time > EMISSION_TIME_MAX {
        return None;
    }
    let be = time.to_be_bytes();
    let mut out = [0_u8; RANDOM_HASH_LEN];
    let (head, tail) = out.split_first_chunk_mut::<EMISSION_RANDOM_LEN>()?;
    *head = random;
    tail.copy_from_slice(be.last_chunk::<5>()?);
    Some(out)
}
