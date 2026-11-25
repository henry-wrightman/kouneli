//! A KISS TNC's interface (ADR 0015 decision 3, D101, D102), with no I/O:
//! the configuration a region must allow, and the [`KissSession`] that
//! sets the TNC up, frames each packet as a data frame on port 0, keeps
//! READY flow control, and drops and counts what isn't a packet.
//!
//! Licence-free bands only for now: the amateur region is refused until a
//! TNC can identify its station (spec §7).

mod session;

use core::fmt;
use core::num::NonZeroU32;
use core::time::Duration;

use ami_types::limits::MTU;

use crate::radio::{
    AirtimeModel, BitRateAirtime, ChannelSpan, HostLink, LimitError, RadioRules, Region,
    RegionError, TransmitGate,
};

pub use session::{KissOutput, KissSendError, KissSession, KissStats, OPEN_DELAY, READY_TIMEOUT};

/// Bytes the TNC's HDLC framing adds to each frame on air: a flag at each
/// end and a 16-bit checksum.
pub const FRAME_OVERHEAD_BYTES: u16 = 4;

/// Bits per hundred HDLC's bit stuffing adds at most (ADR 0015).
pub const STUFFING_PERCENT: u8 = 20;

/// KISS's TNC setting commands.
const TX_DELAY: u8 = 0x01;
const PERSISTENCE: u8 = 0x02;
const SLOT_TIME: u8 = 0x03;
const TX_TAIL: u8 = 0x04;
const FULL_DUPLEX: u8 = 0x05;

/// A delay setting's unit, 10 ms, in nanoseconds.
const UNIT_NANOS: u128 = 10_000_000;

/// The TNC's channel access and keying, sent to it at start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TncSettings {
    /// How long the transmitter keys up before data, rounded up to 10 ms.
    pub tx_delay: Duration,
    /// The chance, out of 256, that the TNC sends in a free slot.
    pub persistence: u8,
    /// How long a slot is, rounded up to 10 ms.
    pub slot_time: Duration,
    /// How long the transmitter stays keyed after data, rounded up to 10 ms.
    pub tx_tail: Duration,
}

/// How to set up a KISS TNC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KissConfig {
    /// The region whose limits apply (spec §7).
    pub region: Region,
    /// The channel the radio uses.
    pub channel: ChannelSpan,
    /// The rate on air, in bits a second.
    pub bits_per_second: NonZeroU32,
    /// The transmit power the operator set on the radio, in whole dBm. Ami
    /// can't set or read it, so this is a declaration, checked against the
    /// region's limit.
    pub tx_power_dbm: u8,
    /// The TNC's settings.
    pub tnc: TncSettings,
    /// Whether the TNC answers each frame with READY (D101).
    pub flow_control: bool,
    /// The longest packet the TNC takes in one frame. Ami doesn't split
    /// packets, so it must take the MTU.
    pub max_frame: usize,
}

/// Why a configuration was refused before anything was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KissConfigError {
    /// The region doesn't allow the channel (RADIO-1).
    Region(RegionError),
    /// The declared power is above the region's limit on the channel.
    TxPower {
        /// The power declared.
        dbm: u8,
        /// The most the region allows.
        max_dbm: u8,
    },
    /// The amateur region, refused until a TNC can identify (spec §7).
    Amateur,
    /// The TNC can't take a whole packet in one frame.
    FrameTooSmall {
        /// The longest it takes.
        max_frame: usize,
    },
    /// A setting longer than its command can hold: this command's.
    Setting {
        /// The setting's command byte.
        setting: u8,
    },
    /// The region's airtime limit couldn't be set up.
    Airtime(LimitError),
}

impl fmt::Display for KissConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Region(error) => error.fmt(f),
            Self::TxPower { dbm, max_dbm } => {
                write!(f, "{dbm} dBm is above the {max_dbm} dBm the region allows")
            }
            Self::Amateur => f.write_str(
                "amateur use needs a TNC that identifies with a callsign, which none does yet",
            ),
            Self::FrameTooSmall { max_frame } => write!(
                f,
                "a TNC that takes {max_frame}-byte frames can't carry a {MTU}-byte packet"
            ),
            Self::Setting { setting } => write!(f, "TNC setting {setting:#04x} is too long"),
            Self::Airtime(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for KissConfigError {}

impl KissConfig {
    /// What the region allows on the channel, once the declared power is
    /// within its limit.
    ///
    /// # Errors
    ///
    /// [`KissConfigError::Amateur`] for the amateur region,
    /// [`KissConfigError::Region`] if the region doesn't allow the channel,
    /// or [`KissConfigError::TxPower`] if the power is above its limit.
    pub fn rules(&self) -> Result<RadioRules, KissConfigError> {
        if self.region == Region::Amateur {
            return Err(KissConfigError::Amateur);
        }
        let rules = self
            .region
            .rules(self.channel)
            .map_err(KissConfigError::Region)?;
        match rules.max_tx_power_dbm {
            Some(max_dbm) if self.tx_power_dbm > max_dbm => Err(KissConfigError::TxPower {
                dbm: self.tx_power_dbm,
                max_dbm,
            }),
            _ => Ok(rules),
        }
    }

    /// How the radio's frames take air: the packet and HDLC's framing at
    /// the bit rate, with room for bit stuffing, keyed for TX delay and tail
    /// as the TNC is set them, rounded up to 10 ms.
    #[must_use]
    pub fn airtime(&self) -> BitRateAirtime {
        BitRateAirtime {
            bits_per_second: self.bits_per_second,
            frame_overhead_bytes: FRAME_OVERHEAD_BYTES,
            stuffing_percent: STUFFING_PERCENT,
            keying: round_up(self.tnc.tx_delay).saturating_add(round_up(self.tnc.tx_tail)),
        }
    }

    /// The transmit gate for this TNC, behind `link`, with no frames sent.
    ///
    /// # Errors
    ///
    /// Whatever [`KissSession::new`] would refuse the configuration for, or
    /// [`KissConfigError::Airtime`].
    pub fn gate(&self, link: HostLink) -> Result<TransmitGate, KissConfigError> {
        self.check()?;
        let model = AirtimeModel::BitRate(self.airtime());
        TransmitGate::with(self.rules()?, model, link).map_err(KissConfigError::Airtime)
    }

    /// The setting commands written at start, in order: TX delay,
    /// persistence, slot time, TX tail, and full duplex off.
    ///
    /// # Errors
    ///
    /// [`KissConfigError::Setting`] for a delay over 2,550 ms.
    fn settings(&self) -> Result<[(u8, u8); 5], KissConfigError> {
        Ok([
            (TX_DELAY, units(self.tnc.tx_delay, TX_DELAY)?),
            (PERSISTENCE, self.tnc.persistence),
            (SLOT_TIME, units(self.tnc.slot_time, SLOT_TIME)?),
            (TX_TAIL, units(self.tnc.tx_tail, TX_TAIL)?),
            (FULL_DUPLEX, 0),
        ])
    }

    /// Everything a session checks before writing anything.
    fn check(&self) -> Result<[(u8, u8); 5], KissConfigError> {
        self.rules()?;
        if self.max_frame < MTU {
            return Err(KissConfigError::FrameTooSmall {
                max_frame: self.max_frame,
            });
        }
        self.settings()
    }
}

/// `delay` in a setting's 10 ms units, rounded up.
fn units(delay: Duration, setting: u8) -> Result<u8, KissConfigError> {
    u8::try_from(delay.as_nanos().div_ceil(UNIT_NANOS))
        .map_err(|_| KissConfigError::Setting { setting })
}

/// `delay` rounded up to the next 10 ms, as the TNC is set it.
fn round_up(delay: Duration) -> Duration {
    let nanos = delay
        .as_nanos()
        .div_ceil(UNIT_NANOS)
        .saturating_mul(UNIT_NANOS);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}
