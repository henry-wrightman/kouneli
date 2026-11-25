//! What each region allows on a channel (spec §7 radio limits, invariants
//! RADIO-1 and CRYPTO-1, decision register D53).
//!
//! The values follow spec §7, which marks them *verify against current
//! regulations*, and nothing beyond it. Where the spec gives a choice, the
//! stricter value applies: an EU channel outside 869.4–869.65 MHz, or
//! crossing its edges, gets 0.1%. A channel the spec's rows don't cover is
//! refused.

use core::fmt;
use core::num::NonZeroU32;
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
    /// An amateur band. Encryption is refused; the band and airtime are the
    /// licence holder's to keep.
    Amateur,
}

/// One LoRa channel: its centre and bandwidth. A region judges it as the
/// [`ChannelSpan`] it occupies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Channel {
    /// Centre frequency in hertz.
    pub frequency_hz: u64,
    /// Signal bandwidth.
    pub bandwidth: Bandwidth,
}

/// The spectrum any radio's channel occupies: its centre and its width in
/// hertz, such as a 12.5 kHz FM channel (ADR 0015).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ChannelSpan {
    /// Centre frequency in hertz.
    pub frequency_hz: u64,
    /// Occupied width in hertz.
    pub width_hz: NonZeroU32,
}

impl From<Channel> for ChannelSpan {
    fn from(channel: Channel) -> Self {
        Self {
            frequency_hz: channel.frequency_hz,
            // Every LoRa bandwidth is at least 7,813 Hz.
            width_hz: NonZeroU32::new(channel.bandwidth.hz()).unwrap_or(NonZeroU32::MIN),
        }
    }
}

/// What a region allows on a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RadioRules {
    /// The airtime limit, or `None` where the region sets none.
    pub airtime: Option<AirtimeLimit>,
    /// Whether encrypted traffic may be sent (CRYPTO-1).
    pub encryption: bool,
    /// The highest transmit power allowed, in whole dBm, or `None` where
    /// spec §7 names none.
    pub max_tx_power_dbm: Option<u8>,
}

/// Why a channel was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionError {
    /// Some of the channel lies outside the region's band.
    OutsideBand {
        /// The channel's centre frequency.
        frequency_hz: u64,
    },
    /// The channel is in the band, but no row of spec §7 covers it, such as
    /// a US channel narrower than 500 kHz that doesn't hop.
    NotCovered {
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
            Self::NotCovered { frequency_hz } => {
                write!(f, "no radio limit covers a channel at {frequency_hz} Hz")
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

    const fn overlaps(self, low: u64, high: u64) -> bool {
        low < self.high && self.low < high
    }
}

const HOUR: Duration = Duration::from_secs(3_600);
const EU_868: Band = Band {
    low: 863_000_000,
    high: 870_000_000,
};
/// The EU sub-band spec §7 names: 10%.
const EU_TEN_PERCENT: Band = Band {
    low: 869_400_000,
    high: 869_650_000,
};
const EU_TEN_PERCENT_PPM: u32 = 100_000;
/// Spec §7's 500 mW there, in whole dBm: 27 dBm is 501 mW, so 26.
const EU_TEN_PERCENT_MAX_DBM: u8 = 26;
/// Elsewhere in the EU band: the stricter of the spec's 1% or 0.1%.
const EU_DEFAULT_PPM: u32 = 1_000;
const US_915: Band = Band {
    low: 902_000_000,
    high: 928_000_000,
};
/// The only width §7's US digital-modulation row takes: 500 kHz.
const US_DIGITAL_WIDTH_HZ: u32 = Bandwidth::Khz500.hz();

impl Region {
    /// What this region allows on `channel`, a [`Channel`] or a
    /// [`ChannelSpan`].
    ///
    /// # Errors
    ///
    /// [`RegionError::OutsideBand`] if any of the channel lies outside the
    /// region's band, or [`RegionError::NotCovered`] if no row of spec §7
    /// covers it.
    pub fn rules(self, channel: impl Into<ChannelSpan>) -> Result<RadioRules, RegionError> {
        let channel = channel.into();
        let frequency_hz = channel.frequency_hz;
        let outside = RegionError::OutsideBand { frequency_hz };
        let half = u64::from(channel.width_hz.get().div_ceil(2));
        let low = frequency_hz.checked_sub(half).ok_or(outside)?;
        let high = frequency_hz.saturating_add(half);
        match self {
            Self::Eu868 if EU_868.holds(low, high) => {
                let ppm = if EU_TEN_PERCENT.holds(low, high) {
                    EU_TEN_PERCENT_PPM
                } else {
                    EU_DEFAULT_PPM
                };
                // The stricter rule again: a channel reaching into the band
                // gets its power limit.
                let max_tx_power_dbm = EU_TEN_PERCENT
                    .overlaps(low, high)
                    .then_some(EU_TEN_PERCENT_MAX_DBM);
                Ok(RadioRules {
                    airtime: Some(AirtimeLimit {
                        window: HOUR,
                        max_share_ppm: ppm,
                    }),
                    encryption: true,
                    max_tx_power_dbm,
                })
            }
            // No radio Kouneli drives hops, so §7's hopping row never applies.
            Self::Us915 if US_915.holds(low, high) => {
                if channel.width_hz.get() == US_DIGITAL_WIDTH_HZ {
                    Ok(RadioRules {
                        airtime: None,
                        encryption: true,
                        max_tx_power_dbm: None,
                    })
                } else {
                    Err(RegionError::NotCovered { frequency_hz })
                }
            }
            Self::Amateur if low > 0 => Ok(RadioRules {
                airtime: None,
                encryption: false,
                max_tx_power_dbm: None,
            }),
            Self::Eu868 | Self::Us915 | Self::Amateur => Err(outside),
        }
    }
}
