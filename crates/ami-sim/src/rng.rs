//! Seeded pseudo-random numbers for simulation. Not for cryptography.

use core::num::NonZeroU64;

/// Parts per million: a probability or share from 0 to 1,000,000 inclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ppm(u32);

impl Ppm {
    /// 0, never.
    pub const ZERO: Self = Self(0);
    /// 1,000,000, always.
    pub const ONE: Self = Self(PPM_SCALE);

    /// `ppm` parts per million, or `None` above 1,000,000.
    #[must_use]
    pub const fn new(ppm: u32) -> Option<Self> {
        if ppm <= PPM_SCALE {
            Some(Self(ppm))
        } else {
            None
        }
    }

    /// The value in parts per million.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

const PPM_SCALE: u32 = 1_000_000;
const PPM_BOUND: NonZeroU64 = match NonZeroU64::new(1_000_000) {
    Some(bound) => bound,
    None => NonZeroU64::MIN,
};

/// SplitMix64 (Steele, Lea and Flood, 2014): a small, fast generator whose
/// whole state is one `u64`. Good enough for simulation, never for keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimRng {
    state: u64,
}

impl SimRng {
    /// A generator seeded with `seed`. Equal seeds give equal sequences.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ z.wrapping_shr(30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ z.wrapping_shr(27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ z.wrapping_shr(31)
    }

    /// A uniform value in `0..bound`, without modulo bias.
    pub fn below(&mut self, bound: NonZeroU64) -> u64 {
        // Values below `threshold` would make the low residues more likely.
        // Fewer than half of all values are rejected, so this ends quickly.
        let threshold = bound.get().wrapping_neg() % bound;
        loop {
            let x = self.next_u64();
            if x >= threshold {
                return x % bound;
            }
        }
    }

    /// A uniform value in `0..=max`.
    pub fn at_most(&mut self, max: u64) -> u64 {
        match max.checked_add(1).and_then(NonZeroU64::new) {
            Some(bound) => self.below(bound),
            None => self.next_u64(),
        }
    }

    /// `true` with probability `p`. The values drawn do not depend on `p`, so
    /// the sequence that follows does not either.
    pub fn chance(&mut self, p: Ppm) -> bool {
        self.below(PPM_BOUND) < u64::from(p.get())
    }

    /// A new generator seeded from this one, for an independent stream (one
    /// per link, say) that does not shift when other streams draw more.
    pub fn fork(&mut self) -> Self {
        Self::new(self.next_u64())
    }
}
