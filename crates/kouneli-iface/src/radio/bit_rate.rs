//! Time on air for a radio that sends at a fixed bit rate, such as a packet
//! radio behind a KISS TNC (ADR 0015 decision 2). LoRa's has its own
//! formula, in [`super::LoraParams`].

use core::num::NonZeroU32;
use core::time::Duration;

const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// How a fixed bit rate radio's frames take air.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BitRateAirtime {
    /// The rate on air, in bits a second.
    pub bits_per_second: NonZeroU32,
    /// Bytes each frame adds on air, such as its flags and checksum.
    pub frame_overhead_bytes: u16,
    /// Extra bits per hundred, for the bit stuffing the framing may add.
    pub stuffing_percent: u8,
    /// Time each transmission adds beyond its bits, such as keying the
    /// transmitter up and its tail.
    pub keying: Duration,
}

impl BitRateAirtime {
    /// Time on air for a frame carrying `len` bytes, rounded up to the
    /// nanosecond. Saturates rather than overflow.
    #[must_use]
    pub fn time_on_air(&self, len: usize) -> Duration {
        let bytes = u64::try_from(len)
            .unwrap_or(u64::MAX)
            .saturating_add(u64::from(self.frame_overhead_bytes));
        // Hundredths of a bit, so the stuffing stays whole.
        let centibits = bytes
            .saturating_mul(8)
            .saturating_mul(100_u64.saturating_add(u64::from(self.stuffing_percent)));
        let per_second = u64::from(self.bits_per_second.get()).saturating_mul(100);
        let nanos = u128::from(centibits)
            .saturating_mul(u128::from(NANOS_PER_SECOND))
            .div_ceil(u128::from(per_second));
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)).saturating_add(self.keying)
    }
}
