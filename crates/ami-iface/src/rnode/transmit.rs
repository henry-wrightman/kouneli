//! Whether a packet may go out on the radio, and when (spec §7, invariants
//! RADIO-1 and CRYPTO-1, decision register D64). No I/O: the driver asks
//! before it writes each packet, and writes it at the slot it's given.
//!
//! On a channel that refuses encryption (amateur use), only packets that
//! carry nothing encrypted go out. Every frame is charged to the region's
//! airtime limit for longer than it can be on air: from when the driver may
//! write it until it must be over, whatever the serial port and the device
//! add before it starts. So frames the device delays unevenly still keep
//! within every window. Frames queue behind each other, since the radio
//! sends one at a time, and never further ahead than a bound.

use core::fmt;
use core::time::Duration;

use ami_types::limits::MTU;
use ami_wire::Packet;

use super::session::{ConfigError, RnodeConfig};
use crate::radio::{DutyCycleError, DutyCycleLimiter, LoraParams, MAX_LORA_PAYLOAD};

/// Bytes allowed for the device's own header in each LoRa packet it sends.
/// The device splits a packet longer than one LoRa packet holds; how, and
/// what it adds, is *Hardware* (ADR 0005), so this is a guess on the long
/// side (*provisional*).
pub const PART_HEADER_ALLOWANCE: usize = 4;
const _: () = assert!(PART_HEADER_ALLOWANCE < MAX_LORA_PAYLOAD);

/// Preamble symbols allowed for each LoRa packet. The device's own is
/// *Hardware*, so this is a guess on the long side (*provisional*).
pub const PREAMBLE_ALLOWANCE: u16 = 20;

/// Time allowed for the device between taking a frame and starting to send
/// it, such as to check the channel is clear. *Hardware*, so *provisional*.
pub const DEVICE_DELAY_ALLOWANCE: Duration = Duration::from_millis(50);

/// The longest an RNode waits, listening first, once the channel clears
/// before it transmits: the access rule's backoff that a group packet's
/// deadline allows for (ADR 0016 decision 5, *provisional* until real
/// radios are measured, Phase 3 item 16).
pub const LISTEN_BACKOFF_MAX: Duration = Duration::from_millis(1_600);

/// The furthest ahead of now a frame may be booked (*provisional*), so the
/// driver never holds more than this much waiting.
pub const MAX_BACKLOG: Duration = Duration::from_secs(30);

/// The serial port's speed (D57), in bits a second, ten bits to a byte.
const SERIAL_BITS_PER_SECOND: u64 = 115_200;

/// Transmissions the airtime limiter remembers in a window (*provisional*).
/// Past this many in an hour, frames are refused rather than forgotten.
const DUTY_HISTORY: usize = 4_096;

/// When a packet may be sent, and how long the radio counts as busy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    /// When the driver may write it: now, or when the frame before is over.
    pub start: Duration,
    /// Its time on air, over every part.
    pub airtime: Duration,
    /// When it must be over: its time on air after the time to write it to
    /// the device and the device's delay. The next frame starts no earlier.
    pub end: Duration,
}

/// Why a packet wasn't admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It carries or announces encrypted traffic, and the channel is for
    /// amateur use (CRYPTO-1).
    Encrypted,
    /// It doesn't parse, so the channel can't tell whether it's encrypted.
    Unreadable,
    /// It's longer than a packet may be.
    TooLong {
        /// Its length.
        len: usize,
    },
    /// It would wait longer than [`MAX_BACKLOG`] behind the frames before.
    Backlog,
    /// The region's airtime limit has no room for it (RADIO-1).
    Airtime(DutyCycleError),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encrypted => f.write_str("encrypted traffic on an amateur channel"),
            Self::Unreadable => f.write_str("a packet that doesn't parse"),
            Self::TooLong { len } => write!(f, "a {len}-byte packet is too long"),
            Self::Backlog => f.write_str("too many frames already waiting"),
            Self::Airtime(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for Refusal {}

/// Decides, packet by packet, what an RNode may send.
#[derive(Clone, Debug)]
pub struct TransmitGate {
    encryption: bool,
    lora: LoraParams,
    limiter: Option<DutyCycleLimiter>,
    /// When the last frame admitted must be over.
    free_at: Duration,
}

impl TransmitGate {
    /// A gate for `config`, with no frames sent yet.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] if the region refuses the channel or the transmit
    /// power, or its airtime limit can't be set up.
    pub fn new(config: &RnodeConfig) -> Result<Self, ConfigError> {
        let rules = config.rules()?;
        let limiter = rules
            .airtime
            .map(|limit| DutyCycleLimiter::new(limit, DUTY_HISTORY))
            .transpose()
            .map_err(ConfigError::Airtime)?;
        let lora = LoraParams::new(
            config.spreading_factor,
            config.channel.bandwidth,
            config.coding_rate,
        );
        Ok(Self {
            encryption: rules.encryption,
            lora: LoraParams {
                preamble_symbols: PREAMBLE_ALLOWANCE,
                ..lora
            },
            limiter,
            free_at: Duration::ZERO,
        })
    }

    /// When the radio is free again: when the last frame admitted must be
    /// over. A driver that admits a packet only from then, and writes it at
    /// once, is charged from when it really writes it.
    #[must_use]
    pub const fn free_at(&self) -> Duration {
        self.free_at
    }

    /// Admits `packet` at `now`, on the gate's own clock (for an
    /// [`super::Rnode`], the time since it was made), and says when to write
    /// it. A refused packet changes nothing.
    ///
    /// # Errors
    ///
    /// [`Refusal`] says why it may not be sent.
    pub fn admit(&mut self, packet: &[u8], now: Duration) -> Result<Slot, Refusal> {
        let airtime = self.airtime(packet.len())?;
        if !self.encryption {
            let parsed = Packet::parse(packet, MTU).map_err(|_| Refusal::Unreadable)?;
            if parsed.flags.carries_encryption() {
                return Err(Refusal::Encrypted);
            }
        }
        let start = now.max(self.free_at);
        if start.saturating_sub(now) > MAX_BACKLOG {
            return Err(Refusal::Backlog);
        }
        let end = start
            .saturating_add(serial_time(packet.len()))
            .saturating_add(DEVICE_DELAY_ALLOWANCE)
            .saturating_add(airtime);
        if let Some(limiter) = &mut self.limiter {
            limiter.try_transmit(start, end).map_err(Refusal::Airtime)?;
        }
        self.free_at = end;
        Ok(Slot {
            start,
            airtime,
            end,
        })
    }

    /// Time on air for a packet of `len` bytes: the device sends it in parts
    /// of at most one LoRa packet each, with room for its header in every
    /// part.
    ///
    /// # Errors
    ///
    /// [`Refusal::TooLong`] above the MTU.
    pub fn airtime(&self, len: usize) -> Result<Duration, Refusal> {
        packet_airtime(&self.lora, len)
    }
}

/// Time on air with `lora` for a packet of `len` bytes, sent as an RNode
/// sends it: in parts of at most one LoRa packet each, with room for the
/// device's header in every part. The simulator uses it too (D85).
///
/// # Errors
///
/// [`Refusal::TooLong`] above the MTU.
pub fn packet_airtime(lora: &LoraParams, len: usize) -> Result<Duration, Refusal> {
    if len > MTU {
        return Err(Refusal::TooLong { len });
    }
    let part = MAX_LORA_PAYLOAD.saturating_sub(PART_HEADER_ALLOWANCE);
    let mut left = len;
    let mut total = Duration::ZERO;
    loop {
        let carried = left.min(part);
        let on_air = lora
            .time_on_air(carried.saturating_add(PART_HEADER_ALLOWANCE))
            .map_err(|_| Refusal::TooLong { len })?;
        total = total.saturating_add(on_air);
        left = left.saturating_sub(carried);
        if left == 0 {
            return Ok(total);
        }
    }
}

/// The longest an RNode takes to start transmitting a packet of `len` bytes
/// once it is handed over: the serial write and the device's delay. A
/// group packet's reply slot allows for it (D90).
#[must_use]
pub fn start_delay(len: usize) -> Duration {
    serial_time(len).saturating_add(DEVICE_DELAY_ALLOWANCE)
}

/// The longest it takes to write a packet of `len` bytes to the device: KISS
/// framing at most doubles each byte and adds three, at ten bits a byte.
fn serial_time(len: usize) -> Duration {
    let bytes = u64::try_from(len)
        .unwrap_or(u64::MAX)
        .saturating_mul(2)
        .saturating_add(3);
    let nanos = bytes
        .saturating_mul(10)
        .saturating_mul(1_000_000_000)
        .div_ceil(SERIAL_BITS_PER_SECOND);
    Duration::from_nanos(nanos)
}
