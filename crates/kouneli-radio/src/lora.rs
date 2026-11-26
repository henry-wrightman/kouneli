//! LoRa time-on-air, from Semtech's published formula (SX1276 datasheet,
//! section 4.1.1.7, and application note AN1200.13).
//!
//! All arithmetic is in integers. Every supported bandwidth is 500 kHz divided
//! by a whole number, so the symbol time `2^SF / BW` is a whole number of
//! nanoseconds and time-on-air is exact.

use core::fmt;
use core::time::Duration;

/// Largest LoRa payload the SX127x and SX126x radios accept, in bytes.
pub const MAX_LORA_PAYLOAD: usize = 255;

/// Spreading factor, 7 to 12. SF5 and SF6 are left out because they need
/// implicit headers or a different preamble formula on some radios.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpreadingFactor(u8);

impl SpreadingFactor {
    /// `sf` if it is in 7..=12.
    #[must_use]
    pub const fn new(sf: u8) -> Option<Self> {
        if 7 <= sf && sf <= 12 {
            Some(Self(sf))
        } else {
            None
        }
    }

    /// The spreading factor as a number.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// Chips per symbol, `2^SF`.
    fn chips(self) -> u64 {
        1_u64.wrapping_shl(u32::from(self.0))
    }
}

/// Signal bandwidth. Each value is 500 kHz divided by a whole number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bandwidth {
    /// 7.8125 kHz.
    Khz7_8,
    /// 10.4167 kHz.
    Khz10_4,
    /// 15.625 kHz.
    Khz15_6,
    /// 20.833 kHz.
    Khz20_8,
    /// 31.25 kHz.
    Khz31_25,
    /// 41.667 kHz.
    Khz41_7,
    /// 62.5 kHz.
    Khz62_5,
    /// 125 kHz.
    Khz125,
    /// 250 kHz.
    Khz250,
    /// 500 kHz.
    Khz500,
}

impl Bandwidth {
    /// The bandwidth in hertz, rounded up.
    #[must_use]
    pub const fn hz(self) -> u32 {
        500_000_u32.div_ceil(self.divisor())
    }

    /// `d` such that the bandwidth is 500 kHz / `d`.
    const fn divisor(self) -> u32 {
        match self {
            Self::Khz7_8 => 64,
            Self::Khz10_4 => 48,
            Self::Khz15_6 => 32,
            Self::Khz20_8 => 24,
            Self::Khz31_25 => 16,
            Self::Khz41_7 => 12,
            Self::Khz62_5 => 8,
            Self::Khz125 => 4,
            Self::Khz250 => 2,
            Self::Khz500 => 1,
        }
    }
}

/// Forward error correction rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodingRate {
    /// 4/5.
    Cr4_5,
    /// 4/6.
    Cr4_6,
    /// 4/7.
    Cr4_7,
    /// 4/8.
    Cr4_8,
}

impl CodingRate {
    /// The `x` in 4/x: coded bits per 4 data bits, `CR + 4` in Semtech's
    /// formula.
    #[must_use]
    pub const fn denominator(self) -> u8 {
        match self {
            Self::Cr4_5 => 5,
            Self::Cr4_6 => 6,
            Self::Cr4_7 => 7,
            Self::Cr4_8 => 8,
        }
    }

    fn coded_bits(self) -> u64 {
        u64::from(self.denominator())
    }
}

/// Whether frames carry an explicit PHY header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeaderMode {
    /// A header with length, coding rate and CRC flag (the usual case).
    Explicit,
    /// No header; both ends are configured in advance.
    Implicit,
}

/// Low data rate optimisation (`DE` in Semtech's formula).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LowDataRateOptimize {
    /// On when the symbol time is 16 ms or more, as Semtech recommends.
    Auto,
    /// Always on.
    On,
    /// Always off.
    Off,
}

/// Why time-on-air could not be computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoraError {
    /// The payload is longer than one LoRa frame can carry.
    PayloadTooLarge {
        /// Requested payload length in bytes.
        len: usize,
        /// [`MAX_LORA_PAYLOAD`].
        max: usize,
    },
}

impl fmt::Display for LoraError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooLarge { len, max } => {
                write!(f, "LoRa payload of {len} bytes exceeds {max}")
            }
        }
    }
}

impl core::error::Error for LoraError {}

/// LoRa modem settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LoraParams {
    /// Spreading factor.
    pub spreading_factor: SpreadingFactor,
    /// Signal bandwidth.
    pub bandwidth: Bandwidth,
    /// Coding rate.
    pub coding_rate: CodingRate,
    /// Programmed preamble length in symbols; the radio adds 4.25 more.
    pub preamble_symbols: u16,
    /// Explicit or implicit header.
    pub header: HeaderMode,
    /// Whether the payload carries a CRC.
    pub crc: bool,
    /// Low data rate optimisation.
    pub low_data_rate: LowDataRateOptimize,
}

/// Nanoseconds per chip at 500 kHz.
const NS_PER_CHIP_AT_500KHZ: u64 = 2_000;
/// Semtech recommends low data rate optimisation from this symbol time.
const LDRO_THRESHOLD_NS: u64 = 16_000_000;

impl LoraParams {
    /// Settings with an 8-symbol preamble, explicit header, CRC on and
    /// automatic low data rate optimisation.
    #[must_use]
    pub const fn new(sf: SpreadingFactor, bw: Bandwidth, cr: CodingRate) -> Self {
        Self {
            spreading_factor: sf,
            bandwidth: bw,
            coding_rate: cr,
            preamble_symbols: 8,
            header: HeaderMode::Explicit,
            crc: true,
            low_data_rate: LowDataRateOptimize::Auto,
        }
    }

    /// Duration of one symbol, `2^SF / BW`.
    #[must_use]
    pub fn symbol_time(&self) -> Duration {
        Duration::from_nanos(self.symbol_ns())
    }

    /// Time on air for a frame carrying `payload_len` bytes.
    pub fn time_on_air(&self, payload_len: usize) -> Result<Duration, LoraError> {
        let too_large = LoraError::PayloadTooLarge {
            len: payload_len,
            max: MAX_LORA_PAYLOAD,
        };
        if payload_len > MAX_LORA_PAYLOAD {
            return Err(too_large);
        }
        let len = u64::try_from(payload_len).map_err(|_| too_large)?;
        // Count quarter symbols so the preamble's extra 4.25 stays whole.
        let quarters = u64::from(self.preamble_symbols)
            .saturating_add(self.payload_symbols(len))
            .saturating_mul(4)
            .saturating_add(17);
        // A quarter symbol lasts 2^SF * d * 500 ns. The largest possible
        // product is below 2^46, so saturation never happens in practice.
        let ns = quarters
            .saturating_mul(self.spreading_factor.chips())
            .saturating_mul(u64::from(self.bandwidth.divisor()))
            .saturating_mul(NS_PER_CHIP_AT_500KHZ / 4);
        Ok(Duration::from_nanos(ns))
    }

    /// Raw bit rate in bits per second, rounded down:
    /// `SF * 4 / (CR + 4) * BW / 2^SF`.
    #[must_use]
    pub fn nominal_bit_rate_bps(&self) -> u64 {
        let numerator = u64::from(self.spreading_factor.get()).saturating_mul(4 * 500_000);
        let denominator = self
            .coding_rate
            .coded_bits()
            .saturating_mul(u64::from(self.bandwidth.divisor()))
            .saturating_mul(self.spreading_factor.chips());
        numerator.checked_div(denominator).unwrap_or(0)
    }

    fn symbol_ns(&self) -> u64 {
        self.spreading_factor
            .chips()
            .saturating_mul(u64::from(self.bandwidth.divisor()))
            .saturating_mul(NS_PER_CHIP_AT_500KHZ)
    }

    fn low_data_rate_on(&self) -> bool {
        match self.low_data_rate {
            LowDataRateOptimize::Auto => self.symbol_ns() >= LDRO_THRESHOLD_NS,
            LowDataRateOptimize::On => true,
            LowDataRateOptimize::Off => false,
        }
    }

    /// `8 + max(ceil((8PL - 4SF + 28 + 16CRC - 20IH) / (4(SF - 2DE))) * (CR + 4), 0)`.
    fn payload_symbols(&self, len: u64) -> u64 {
        let sf = u64::from(self.spreading_factor.get());
        let crc = if self.crc { 44 } else { 28 };
        let implicit = if self.header == HeaderMode::Implicit {
            20
        } else {
            0
        };
        let de = if self.low_data_rate_on() { 2 } else { 0 };
        // `crc` folds in the constant 28. The negative terms move to the other
        // side so everything stays unsigned.
        let positive = len.saturating_mul(8).saturating_add(crc);
        let negative = sf.saturating_mul(4).saturating_add(implicit);
        let blocks = match positive.checked_sub(negative) {
            Some(bits) if bits > 0 => {
                let per_block = sf.saturating_sub(de).saturating_mul(4);
                bits.div_ceil(per_block.max(1))
            }
            _ => 0,
        };
        blocks
            .saturating_mul(self.coding_rate.coded_bits())
            .saturating_add(8)
    }
}
