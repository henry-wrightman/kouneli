//! The KISS flags of `kounelid run` (ADR 0015, D104): a TNC on a serial port or
//! a software TNC on this host, and its settings, each given once.
//!
//! The settings that decide what is legal to transmit have no default:
//! with `--kiss` or `--kiss-tcp`, the region, frequency, channel width, bit
//! rate, declared power and the TNC's largest frame must all be given, and
//! a serial port's baud rate. The TNC's own settings default to common
//! packet radio values. The region's rules are checked here, so a refused
//! configuration stops `kounelid` before it starts, as for an RNode (D68).

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use kouneli_iface::kiss::{Kiss, KissConfig, TncSettings};
use kouneli_iface::radio::{ChannelSpan, Identification, Region};
use kouneli_iface::serial::BAUD_RATES;
use kouneli_runner::KissPort;

use crate::callsign_args::for_region;
use crate::cli::ArgsError;
use crate::rnode_args::{once, region};

/// A TNC's serial port.
pub const KISS: &str = "--kiss";
/// A software TNC's KISS port on this host, such as `127.0.0.1:8001`.
pub const KISS_TCP: &str = "--kiss-tcp";
/// The serial port's baud rate, such as 9600.
pub const BAUD: &str = "--kiss-baud";
/// `eu868`, `us915` or `amateur`, which needs the operator's callsign.
pub const REGION: &str = "--kiss-region";
/// The channel's centre frequency in hertz.
pub const FREQUENCY: &str = "--kiss-frequency";
/// The channel's width in hertz, such as 12500 or 25000.
pub const WIDTH: &str = "--kiss-width";
/// The radio's bit rate on air, such as 1200 or 9600.
pub const BIT_RATE: &str = "--kiss-bit-rate";
/// The transmit power set on the radio, in whole dBm: a declaration.
pub const TX_POWER: &str = "--kiss-tx-power";
/// The longest packet the TNC takes in one frame: at least 500.
pub const MAX_FRAME: &str = "--kiss-max-frame";
/// TX delay in milliseconds (300 unless given).
pub const TX_DELAY: &str = "--kiss-tx-delay";
/// Persistence, 0 to 255 (63 unless given).
pub const PERSISTENCE: &str = "--kiss-persistence";
/// Slot time in milliseconds (100 unless given).
pub const SLOT_TIME: &str = "--kiss-slot-time";
/// TX tail in milliseconds (30 unless given).
pub const TX_TAIL: &str = "--kiss-tx-tail";
/// READY flow control, a flag without a value.
pub const FLOW_CONTROL: &str = "--kiss-flow-control";

/// Every KISS flag that takes a value.
pub const FLAGS: [&str; 13] = [
    KISS,
    KISS_TCP,
    BAUD,
    REGION,
    FREQUENCY,
    WIDTH,
    BIT_RATE,
    TX_POWER,
    MAX_FRAME,
    TX_DELAY,
    PERSISTENCE,
    SLOT_TIME,
    TX_TAIL,
];

/// The settings a TNC on a serial port needs given: the baud rate, and the
/// settings that decide what is legal.
pub const REQUIRED: [&str; 7] = [
    REGION, FREQUENCY, WIDTH, BIT_RATE, TX_POWER, MAX_FRAME, BAUD,
];

/// The TNC's settings unless given: common packet radio values.
const DEFAULT_TNC: TncSettings = TncSettings {
    tx_delay: Duration::from_millis(300),
    persistence: 63,
    slot_time: Duration::from_millis(100),
    tx_tail: Duration::from_millis(30),
};

/// The KISS flags seen so far.
#[derive(Debug, Default)]
pub(crate) struct KissArgs {
    serial: Option<PathBuf>,
    tcp: Option<SocketAddr>,
    baud: Option<NonZeroU32>,
    region: Option<Region>,
    frequency_hz: Option<u64>,
    width_hz: Option<NonZeroU32>,
    bit_rate: Option<NonZeroU32>,
    tx_power_dbm: Option<u8>,
    max_frame: Option<usize>,
    tx_delay: Option<Duration>,
    persistence: Option<u8>,
    slot_time: Option<Duration>,
    tx_tail: Option<Duration>,
    flow_control: bool,
}

impl KissArgs {
    /// Takes `value` for `flag`, one of [`FLAGS`].
    pub(crate) fn take(&mut self, flag: &'static str, value: &str) -> Result<(), ArgsError> {
        let invalid = || ArgsError::Invalid(flag, value.to_owned());
        let ms = |v: u64| Duration::from_millis(v);
        match flag {
            KISS => once(&mut self.serial, flag, PathBuf::from(value)),
            KISS_TCP => once(&mut self.tcp, flag, loopback(value).ok_or_else(invalid)?),
            BAUD => once(&mut self.baud, flag, baud(value).ok_or_else(invalid)?),
            REGION => once(&mut self.region, flag, region(value).ok_or_else(invalid)?),
            FREQUENCY => once(&mut self.frequency_hz, flag, number(value, flag)?),
            WIDTH => once(&mut self.width_hz, flag, number(value, flag)?),
            BIT_RATE => once(&mut self.bit_rate, flag, number(value, flag)?),
            TX_POWER => once(&mut self.tx_power_dbm, flag, number(value, flag)?),
            MAX_FRAME => once(&mut self.max_frame, flag, number(value, flag)?),
            TX_DELAY => once(&mut self.tx_delay, flag, ms(number(value, flag)?)),
            PERSISTENCE => once(&mut self.persistence, flag, number(value, flag)?),
            SLOT_TIME => once(&mut self.slot_time, flag, ms(number(value, flag)?)),
            TX_TAIL => once(&mut self.tx_tail, flag, ms(number(value, flag)?)),
            _ => Err(ArgsError::Unknown(flag.to_owned())),
        }
    }

    /// Takes [`FLOW_CONTROL`].
    pub(crate) const fn flow_control(&mut self) {
        self.flow_control = true;
    }

    /// The TNC the flags describe, if `--kiss` or `--kiss-tcp` was given:
    /// every setting that decides what is legal must then be given too, and
    /// the region must allow them. In the amateur region it identifies as
    /// `identification` says. Settings without a TNC are refused, so a
    /// mistake shows.
    pub(crate) fn finish(
        self,
        identification: Option<Identification>,
    ) -> Result<Option<(KissPort, KissConfig)>, ArgsError> {
        let port = match (self.serial.clone(), self.tcp, self.baud) {
            (None, None, _) => {
                return match self.first_setting() {
                    Some(flag) => Err(ArgsError::NoKiss(flag)),
                    None => Ok(None),
                };
            }
            (Some(_), Some(_), _) => return Err(ArgsError::Conflict(KISS, KISS_TCP)),
            (None, Some(_), Some(_)) => return Err(ArgsError::Conflict(BAUD, KISS_TCP)),
            (None, Some(addr), None) => KissPort::Tcp(addr),
            (Some(path), None, baud) => KissPort::Serial {
                path,
                baud: baud.ok_or(ArgsError::KissNeeds(BAUD))?,
            },
        };
        let need = ArgsError::KissNeeds;
        let region = self.region.ok_or(need(REGION))?;
        let config = KissConfig {
            region,
            channel: ChannelSpan {
                frequency_hz: self.frequency_hz.ok_or(need(FREQUENCY))?,
                width_hz: self.width_hz.ok_or(need(WIDTH))?,
            },
            bits_per_second: self.bit_rate.ok_or(need(BIT_RATE))?,
            tx_power_dbm: self.tx_power_dbm.ok_or(need(TX_POWER))?,
            tnc: TncSettings {
                tx_delay: self.tx_delay.unwrap_or(DEFAULT_TNC.tx_delay),
                persistence: self.persistence.unwrap_or(DEFAULT_TNC.persistence),
                slot_time: self.slot_time.unwrap_or(DEFAULT_TNC.slot_time),
                tx_tail: self.tx_tail.unwrap_or(DEFAULT_TNC.tx_tail),
            },
            flow_control: self.flow_control,
            max_frame: self.max_frame.ok_or(need(MAX_FRAME))?,
            identification: for_region(identification, region),
        };
        Kiss::new(config, port.link()).map_err(ArgsError::KissRefused)?;
        Ok(Some((port, config)))
    }

    /// The first setting given, if any.
    fn first_setting(&self) -> Option<&'static str> {
        [
            (self.baud.is_some(), BAUD),
            (self.region.is_some(), REGION),
            (self.frequency_hz.is_some(), FREQUENCY),
            (self.width_hz.is_some(), WIDTH),
            (self.bit_rate.is_some(), BIT_RATE),
            (self.tx_power_dbm.is_some(), TX_POWER),
            (self.max_frame.is_some(), MAX_FRAME),
            (self.tx_delay.is_some(), TX_DELAY),
            (self.persistence.is_some(), PERSISTENCE),
            (self.slot_time.is_some(), SLOT_TIME),
            (self.tx_tail.is_some(), TX_TAIL),
            (self.flow_control, FLOW_CONTROL),
        ]
        .into_iter()
        .find_map(|(given, flag)| given.then_some(flag))
    }
}

fn number<T: FromStr>(value: &str, flag: &'static str) -> Result<T, ArgsError> {
    value
        .parse()
        .map_err(|_| ArgsError::Invalid(flag, value.to_owned()))
}

/// Whether `a` and `b` name the same device: the same path, or the same
/// file once links are followed.
pub(crate) fn same_device(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b
        || std::fs::canonicalize(a)
            .ok()
            .is_some_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}

/// A loopback address: a software TNC must be on this host (D103).
fn loopback(value: &str) -> Option<SocketAddr> {
    value
        .parse::<SocketAddr>()
        .ok()
        .filter(|addr| addr.ip().is_loopback())
}

/// One of the baud rates a serial port opens at.
fn baud(value: &str) -> Option<NonZeroU32> {
    value
        .parse()
        .ok()
        .filter(|baud: &NonZeroU32| BAUD_RATES.contains(&baud.get()))
}

#[cfg(test)]
mod tests;
