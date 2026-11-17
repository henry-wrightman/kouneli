//! What each region allows on a channel (spec §7 radio limits, invariants
//! RADIO-1 and CRYPTO-1, decision register D53).
//!
//! The values follow spec §7, which marks them *verify against current
//! regulations*. Where the spec gives a choice, the stricter value applies:
//! an EU channel outside the two sub-bands the spec names, or crossing
//! their edges, gets 0.1%.

use core::fmt;
use core::time::Duration;

use super::duty::AirtimeLimit;
use super::lora::Bandwidth;

/// A regulatory region, or amateur use under a licence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Region {
    /// EU 863–870 MHz (ETSI short-range devices).
    Eu868,
    /// US 902–928 MHz.
    Us915,
    /// An amateur band. Encryption is refused, and airtime is left to the
    /// licence holder.
    Amateur,
}

/// One radio channel: its centre and width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Channel {
    /// Centre frequency in hertz.
    pub frequency_hz: u64,
    /// Signal bandwidth.
    pub bandwidth: Bandwidth,
}

/// What a region allows on a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RadioRules {
    /// The airtime limit, or `None` where the region sets none.
    pub airtime: Option<AirtimeLimit>,
    /// Whether encrypted traffic may be sent (CRYPTO-1).
    pub encryption: bool,
}

/// Why a channel was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionError {
    /// Some of the channel lies outside the region's band.
    OutsideBand {
        /// The channel's centre frequency.
        frequency_hz: u64,
    },
}

impl fmt::Display for RegionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideBand { frequency_hz } => {
                write!(
                    f,
                    "a channel at {frequency_hz} Hz lies outside the region's band"
                )
            }
        }
    }
}

impl core::error::Error for RegionError {}

/// Frequencies from `low` to `high` hertz, inclusive.
#[derive(Clone, Copy)]
struct Band {
    low: u64,
    high: u64,
}

impl Band {
    const fn holds(self, low: u64, high: u64) -> bool {
        self.low <= low && high <= self.high
    }
}

const HOUR: Duration = Duration::from_secs(3_600);
const EU_868: Band = Band {
    low: 863_000_000,
    high: 870_000_000,
};
/// EU sub-bands the spec names, with their duty cycles in ppm.
const EU_SUB_BANDS: [(Band, u32); 2] = [
    (
        Band {
            low: 868_000_000,
            high: 868_600_000,
        },
        10_000,
    ),
    (
        Band {
            low: 869_400_000,
            high: 869_650_000,
        },
        100_000,
    ),
];
/// Elsewhere in the EU band: the stricter of the spec's 1% or 0.1%.
const EU_DEFAULT_PPM: u32 = 1_000;
const US_915: Band = Band {
    low: 902_000_000,
    high: 928_000_000,
};
/// 400 ms per channel in 20 s. An RNode stays on one channel.
const US_DWELL: AirtimeLimit = AirtimeLimit {
    window: Duration::from_secs(20),
    max_share_ppm: 20_000,
};

impl Region {
    /// What this region allows on `channel`.
    ///
    /// # Errors
    ///
    /// [`RegionError::OutsideBand`] if any of the channel lies outside the
    /// region's band.
    pub fn rules(self, channel: Channel) -> Result<RadioRules, RegionError> {
        let outside = RegionError::OutsideBand {
            frequency_hz: channel.frequency_hz,
        };
        let half = channel.bandwidth.hz().div_ceil(2);
        let low = channel.frequency_hz.checked_sub(half).ok_or(outside)?;
        let high = channel.frequency_hz.saturating_add(half);
        match self {
            Self::Eu868 if EU_868.holds(low, high) => {
                let ppm = EU_SUB_BANDS
                    .iter()
                    .find(|(band, _)| band.holds(low, high))
                    .map_or(EU_DEFAULT_PPM, |(_, ppm)| *ppm);
                Ok(RadioRules {
                    airtime: Some(AirtimeLimit {
                        window: HOUR,
                        max_share_ppm: ppm,
                    }),
                    encryption: true,
                })
            }
            Self::Us915 if US_915.holds(low, high) => Ok(RadioRules {
                airtime: (channel.bandwidth != Bandwidth::Khz500).then_some(US_DWELL),
                encryption: true,
            }),
            Self::Amateur if low > 0 => Ok(RadioRules {
                airtime: None,
                encryption: false,
            }),
            Self::Eu868 | Self::Us915 | Self::Amateur => Err(outside),
        }
    }
}
