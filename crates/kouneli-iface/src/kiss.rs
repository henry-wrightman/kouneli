//! A KISS TNC's interface (ADR 0015 decision 3, D101, D102), with no I/O:
//! the configuration a region must allow, and the [`KissSession`] that
//! sets the TNC up, frames each packet as a data frame on port 0, keeps
//! READY flow control, and drops and counts what isn't a packet.
//!
//! On an amateur channel the TNC needs the operator's callsign, and the
//! driver identifies the station with it (spec §7, D106); a callsign
//! anywhere else is refused.

mod session;
mod thread;

use core::fmt;
use core::num::NonZeroU32;
use core::time::Duration;

use kouneli_types::limits::MTU;

use crate::radio::{
    AirtimeModel, BitRateAirtime, ChannelSpan, HostLink, Identification, LimitError, RadioRules,
    Region, RegionError, TransmitGate,
};

pub use session::{KissOutput, KissSendError, KissSession, KissStats, OPEN_DELAY, READY_TIMEOUT};
pub use thread::{Kiss, KissLink, TCP_LINK_BAUD, connect_tnc};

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

/// The TNC's own delay before it sends, beyond its channel access: the
/// RNode's allowance (D64). *Provisional.*
pub const CHANNEL_ACCESS_BASE: Duration = crate::rnode::DEVICE_DELAY_ALLOWANCE;

/// The longest the driver may take to come back to its queue: one timed
/// read.
const DRIVER_TURN: Duration = Duration::from_millis(100);

/// The most a frame is allowed to wait for the channel (*provisional*).
pub const CHANNEL_ACCESS_MAX: Duration = Duration::from_secs(10);

/// The chance, in parts per million, that the TNC hasn't sent by the end of
/// its allowance on a clear channel: 1%.
const LATE_PPM: u64 = 10_000;

/// More slot waits than any persistence needs to reach 1% (255 waits a
/// slot in 256: about 1,200).
const WAITS_MAX: u32 = 2_000;

/// A delay setting's unit, 10 ms, in nanoseconds.
const UNIT_NANOS: u128 = 10_000_000;

/// The TNC's channel access and keying, sent to it at start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TncSettings {
    /// How long the transmitter keys up before data, rounded up to 10 ms.
    pub tx_delay: Duration,
    /// The TNC's persistence: on a clear channel it sends with chance
    /// (persistence + 1) / 256, and otherwise waits a slot.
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
    /// The transmit power the operator set on the radio, in whole dBm. Kouneli
    /// can't set or read it, so this is a declaration, checked against the
    /// region's limit.
    pub tx_power_dbm: u8,
    /// The TNC's settings.
    pub tnc: TncSettings,
    /// Whether the TNC answers each frame with READY (D101).
    pub flow_control: bool,
    /// The longest packet the TNC takes in one frame. Kouneli doesn't split
    /// packets, so it must take the MTU.
    pub max_frame: usize,
    /// How the station identifies: needed on an amateur channel, refused on
    /// any other (spec §7, D106).
    pub identification: Option<Identification>,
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
    /// The amateur region without a callsign to identify with (spec §7).
    Amateur,
    /// A callsign outside the amateur region (D106).
    CallsignOutsideAmateur,
    /// An identification interval too short to hold an identification and
    /// the longest packet after it.
    IntervalTooShort,
    /// The TNC can't take a whole packet in one frame.
    FrameTooSmall {
        /// The longest it takes.
        max_frame: usize,
    },
    /// The TNC's persistence and slot time could hold a frame longer than
    /// [`CHANNEL_ACCESS_MAX`] on a clear channel, past what the gate can
    /// charge for (D103).
    ChannelAccess,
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
            Self::Amateur => f.write_str("amateur use needs the operator's callsign"),
            Self::CallsignOutsideAmateur => {
                f.write_str("a callsign identifies a station on an amateur channel only")
            }
            Self::IntervalTooShort => {
                f.write_str("the identification interval can't hold an identification and a packet")
            }
            Self::FrameTooSmall { max_frame } => write!(
                f,
                "a TNC that takes {max_frame}-byte frames can't carry a {MTU}-byte packet"
            ),
            Self::ChannelAccess => write!(
                f,
                "the TNC's persistence and slot time could hold a frame longer than {} s",
                CHANNEL_ACCESS_MAX.as_secs()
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
    /// [`KissConfigError::Amateur`] for the amateur region without a
    /// callsign, [`KissConfigError::CallsignOutsideAmateur`] for a callsign
    /// elsewhere, [`KissConfigError::Region`] if the region doesn't allow the
    /// channel, or [`KissConfigError::TxPower`] if the power is above its
    /// limit.
    pub fn rules(&self) -> Result<RadioRules, KissConfigError> {
        match (
            self.region == Region::Amateur,
            self.identification.is_some(),
        ) {
            (true, false) => return Err(KissConfigError::Amateur),
            (false, true) => return Err(KissConfigError::CallsignOutsideAmateur),
            _ => {}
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
    /// Whatever [`KissSession::new`] would refuse the configuration for,
    /// [`KissConfigError::Airtime`], or
    /// [`KissConfigError::IntervalTooShort`].
    pub fn gate(&self, link: HostLink) -> Result<TransmitGate, KissConfigError> {
        self.check()?;
        let model = AirtimeModel::BitRate(self.airtime());
        let gate =
            TransmitGate::with(self.rules()?, model, link).map_err(KissConfigError::Airtime)?;
        let gate = match self.identification {
            Some(identification) => gate.identifying(identification),
            None => gate,
        };
        let slack = if self.flow_control {
            DRIVER_TURN.saturating_add(READY_TIMEOUT)
        } else {
            DRIVER_TURN
        };
        if !gate.identification_fits(slack) {
            return Err(KissConfigError::IntervalTooShort);
        }
        Ok(gate)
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
        if channel_access(&self.tnc).is_none() {
            return Err(KissConfigError::ChannelAccess);
        }
        self.settings()
    }
}

/// `delay` in a setting's 10 ms units, rounded up.
fn units(delay: Duration, setting: u8) -> Result<u8, KissConfigError> {
    u8::try_from(delay.as_nanos().div_ceil(UNIT_NANOS))
        .map_err(|_| KissConfigError::Setting { setting })
}

/// How long a TNC set as `tnc` may hold a frame before sending it on a
/// clear channel (D103): [`CHANNEL_ACCESS_BASE`], then a slot for each wait
/// until it has sent with 99% chance, and one more, since some TNCs wait a
/// slot before every draw. `None` if that is over [`CHANNEL_ACCESS_MAX`].
#[must_use]
pub fn channel_access(tnc: &TncSettings) -> Option<Duration> {
    // It sends at once with chance (persistence + 1) / 256, else waits.
    let miss = 255_u64.saturating_sub(u64::from(tnc.persistence));
    let mut late = 1_000_000_u64.saturating_mul(miss).div_ceil(256);
    let mut waits = 1_u32;
    while late > LATE_PPM && waits < WAITS_MAX {
        late = late.saturating_mul(miss).div_ceil(256);
        waits = waits.saturating_add(1);
    }
    let allowance = round_up(tnc.slot_time)
        .saturating_mul(waits)
        .saturating_add(CHANNEL_ACCESS_BASE);
    (allowance <= CHANNEL_ACCESS_MAX).then_some(allowance)
}

/// `delay` rounded up to the next 10 ms, as the TNC is set it.
fn round_up(delay: Duration) -> Duration {
    let nanos = delay
        .as_nanos()
        .div_ceil(UNIT_NANOS)
        .saturating_mul(UNIT_NANOS);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}
