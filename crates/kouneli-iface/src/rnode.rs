//! The RNode host protocol (ADR 0005, decision register D55), with no I/O:
//! the commands Kouneli writes to a device, and strict parsing of the frames it
//! reads back. Frames travel KISS-framed ([`Framing::Kiss`]); a frame is a
//! command byte, then its data.
//!
//! What a real device sends is marked *Hardware* in ADR 0005, so a frame
//! this module doesn't know is named ([`DeviceFrame::Other`]), never acted
//! on. [`Session`] drives one device through detection and its settings.

mod drive;
mod session;
mod thread;
mod transmit;

use core::fmt;

use kouneli_types::limits::MTU;

use crate::framing::Framing;

pub use crate::radio::{
    MAX_BACKLOG, PART_HEADER_ALLOWANCE, Refusal, Slot, TransmitGate, packet_airtime,
};
#[cfg(all(feature = "serial", unix))]
pub use crate::serial::{READ_TIMEOUT, open_port};
pub use drive::{READ_LEN, Record, drive};
pub use session::{
    ANSWER_TIMEOUT, ConfigError, Event, OPEN_DELAY, Output, RnodeConfig, Session, SessionError,
};
pub use thread::{Rnode, start};
#[cfg(all(feature = "serial", unix))]
pub(crate) use transmit::RNODE_BAUD;
pub use transmit::{DEVICE_DELAY_ALLOWANCE, LISTEN_BACKOFF_MAX, PREAMBLE_ALLOWANCE, start_delay};

const DATA: u8 = 0x00;
const FREQUENCY: u8 = 0x01;
const BANDWIDTH: u8 = 0x02;
const TX_POWER: u8 = 0x03;
const SPREADING_FACTOR: u8 = 0x04;
const CODING_RATE: u8 = 0x05;
const RADIO_STATE: u8 = 0x06;
const DETECT: u8 = 0x08;
/// What the host sends with [`DETECT`], and what it takes back from an
/// RNode (ADR 0005).
const DETECT_REQUEST: u8 = 0x73;
const DETECT_ANSWER: u8 = 0x46;

/// A command Kouneli writes to the device. The device answers a setting with
/// the setting it applied, which the driver checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    /// Asks whether an RNode is there.
    Detect,
    /// The centre frequency in hertz.
    Frequency(u32),
    /// The signal bandwidth in hertz.
    Bandwidth(u32),
    /// Transmit power in dBm.
    TxPower(u8),
    /// The spreading factor.
    SpreadingFactor(u8),
    /// The coding rate, as the `x` in 4/x.
    CodingRate(u8),
    /// Turns the radio on or off.
    RadioState(bool),
}

/// A frame read from the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFrame<'a> {
    /// The answer to [`Command::Detect`] that an RNode gives.
    Detected,
    /// A setting the device reports.
    Setting(Command),
    /// A packet the device received, unchecked.
    Packet(&'a [u8]),
    /// A command this module doesn't know.
    Other {
        /// Its command byte.
        command: u8,
    },
}

/// Why a frame was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RnodeError {
    /// The frame has no command byte.
    Empty,
    /// The data is the wrong length for its command.
    Length {
        /// The command byte.
        command: u8,
    },
    /// The data holds a value its command can't have.
    Value {
        /// The command byte.
        command: u8,
    },
    /// The detect answer isn't an RNode's.
    NotAnRnode,
    /// A packet larger than the MTU.
    TooLarge,
}

impl fmt::Display for RnodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("an RNode frame with no command"),
            Self::Length { command } => {
                write!(f, "RNode command {command:#04x} has the wrong length")
            }
            Self::Value { command } => write!(f, "RNode command {command:#04x} has a bad value"),
            Self::NotAnRnode => f.write_str("the device didn't answer as an RNode"),
            Self::TooLarge => f.write_str("a packet larger than the MTU"),
        }
    }
}

impl core::error::Error for RnodeError {}

/// `command`, framed for the device.
#[must_use]
pub fn encode_command(command: Command) -> Vec<u8> {
    let content: &[u8] = match command {
        Command::Detect => &[DETECT, DETECT_REQUEST],
        Command::Frequency(hz) => return frame_u32(FREQUENCY, hz),
        Command::Bandwidth(hz) => return frame_u32(BANDWIDTH, hz),
        Command::TxPower(dbm) => &[TX_POWER, dbm],
        Command::SpreadingFactor(sf) => &[SPREADING_FACTOR, sf],
        Command::CodingRate(cr) => &[CODING_RATE, cr],
        Command::RadioState(on) => &[RADIO_STATE, u8::from(on)],
    };
    Framing::Kiss.encode(content)
}

fn frame_u32(command: u8, value: u32) -> Vec<u8> {
    let [a, b, c, d] = value.to_be_bytes();
    Framing::Kiss.encode(&[command, a, b, c, d])
}

/// `packet`, framed for the device to transmit.
///
/// # Errors
///
/// [`RnodeError::Length`] for an empty packet, [`RnodeError::TooLarge`]
/// for one above the MTU.
pub fn encode_packet(packet: &[u8]) -> Result<Vec<u8>, RnodeError> {
    if packet.is_empty() {
        return Err(RnodeError::Length { command: DATA });
    }
    if packet.len() > MTU {
        return Err(RnodeError::TooLarge);
    }
    let mut content = Vec::with_capacity(packet.len().saturating_add(1));
    content.push(DATA);
    content.extend_from_slice(packet);
    Ok(Framing::Kiss.encode(&content))
}

/// Reads one unescaped frame from the device.
///
/// # Errors
///
/// [`RnodeError`] if the frame is empty, a known command has the wrong
/// length or value, a packet is larger than the MTU, or the detect answer
/// isn't an RNode's.
pub fn parse(frame: &[u8]) -> Result<DeviceFrame<'_>, RnodeError> {
    let (&command, data) = frame.split_first().ok_or(RnodeError::Empty)?;
    let length = RnodeError::Length { command };
    let setting = |c| Ok(DeviceFrame::Setting(c));
    match (command, data) {
        (DATA, []) => Err(length),
        (DATA, packet) if packet.len() > MTU => Err(RnodeError::TooLarge),
        (DATA, packet) => Ok(DeviceFrame::Packet(packet)),
        (DETECT, [DETECT_ANSWER]) => Ok(DeviceFrame::Detected),
        (DETECT, [_]) => Err(RnodeError::NotAnRnode),
        (FREQUENCY, &[a, b, c, d]) => setting(Command::Frequency(u32::from_be_bytes([a, b, c, d]))),
        (BANDWIDTH, &[a, b, c, d]) => setting(Command::Bandwidth(u32::from_be_bytes([a, b, c, d]))),
        (TX_POWER, &[dbm]) => setting(Command::TxPower(dbm)),
        (SPREADING_FACTOR, &[sf]) => setting(Command::SpreadingFactor(sf)),
        (CODING_RATE, &[cr]) => setting(Command::CodingRate(cr)),
        (RADIO_STATE, &[0]) => setting(Command::RadioState(false)),
        (RADIO_STATE, &[1]) => setting(Command::RadioState(true)),
        (RADIO_STATE, &[_]) => Err(RnodeError::Value { command }),
        (DETECT | FREQUENCY | BANDWIDTH | TX_POWER | SPREADING_FACTOR | CODING_RATE, _)
        | (RADIO_STATE, _) => Err(length),
        _ => Ok(DeviceFrame::Other { command }),
    }
}
