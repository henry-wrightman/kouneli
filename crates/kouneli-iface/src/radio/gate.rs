//! Whether a packet may go out on a radio, and when (spec §7, invariants
//! RADIO-1 and CRYPTO-1, decision register D64, ADR 0015). No I/O: a driver
//! asks before it writes each packet to its device, and writes it at the
//! slot it's given.
//!
//! The gate knows a radio only by the region's rules for its channel, how
//! its frames take air, and the host link the frames cross first. On a
//! channel that refuses encryption (amateur use), only packets that carry
//! nothing encrypted go out. Every frame is charged to the region's airtime
//! limit for longer than it can be on air: from when the driver may write it
//! until it must be over, whatever the host link and the device add before
//! it starts. So frames the device delays unevenly still keep within every
//! window. Frames queue behind each other, since a radio sends one at a
//! time, and never further ahead than a bound.

use core::fmt;
use core::num::NonZeroU32;
use core::time::Duration;

use kouneli_types::limits::MTU;
use kouneli_wire::Packet;

use super::identify::{CALLSIGN_FRAME_LEN, Identification, Identifier};
use super::{
    BitRateAirtime, DutyCycleError, DutyCycleLimiter, LimitError, LoraParams, MAX_LORA_PAYLOAD,
    RadioRules,
};

/// Bytes allowed for an RNode's own header in each LoRa packet it sends.
/// The device splits a packet longer than one LoRa packet holds; how, and
/// what it adds, is *Hardware* (ADR 0005), so this is a guess on the long
/// side (*provisional*).
pub const PART_HEADER_ALLOWANCE: usize = 4;
const _: () = assert!(PART_HEADER_ALLOWANCE < MAX_LORA_PAYLOAD);

/// The furthest ahead of now a frame may be booked (*provisional*), so the
/// driver never holds more than this much waiting.
pub const MAX_BACKLOG: Duration = Duration::from_secs(30);

/// Transmissions the airtime limiter remembers in a window (*provisional*).
/// Past this many in an hour, frames are refused rather than forgotten.
const DUTY_HISTORY: usize = 4_096;

const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// How a radio's frames take air.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AirtimeModel {
    /// LoRa, a packet sent as an RNode sends it ([`packet_airtime`]).
    Lora(LoraParams),
    /// A fixed bit rate, such as a packet radio's.
    BitRate(BitRateAirtime),
}

impl AirtimeModel {
    /// Time on air for a packet of `len` bytes.
    ///
    /// # Errors
    ///
    /// [`Refusal::TooLong`] above the MTU.
    pub fn time_on_air(&self, len: usize) -> Result<Duration, Refusal> {
        match self {
            Self::Lora(lora) => packet_airtime(lora, len),
            Self::BitRate(_) if len > MTU => Err(Refusal::TooLong { len }),
            Self::BitRate(rate) => Ok(rate.time_on_air(len)),
        }
    }
}

/// The link from the host to the radio device, which each frame crosses,
/// KISS-framed, before it can start on air.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HostLink {
    /// The link's speed, at ten bits a byte as a serial port sends them.
    pub bits_per_second: NonZeroU32,
    /// Time allowed for the device between taking a frame and starting to
    /// send it, such as to check the channel is clear.
    pub device_delay: Duration,
}

impl HostLink {
    /// The longest a radio takes to start sending a packet of `len` bytes
    /// once it is handed over: the write over this link and the device's
    /// delay.
    #[must_use]
    pub fn start_delay(&self, len: usize) -> Duration {
        self.write_time(len).saturating_add(self.device_delay)
    }

    /// The longest it takes to write a packet of `len` bytes: KISS framing
    /// at most doubles each byte and adds three, at ten bits a byte.
    fn write_time(&self, len: usize) -> Duration {
        let bytes = u64::try_from(len)
            .unwrap_or(u64::MAX)
            .saturating_mul(2)
            .saturating_add(3);
        let nanos = bytes
            .saturating_mul(10)
            .saturating_mul(NANOS_PER_SECOND)
            .div_ceil(u64::from(self.bits_per_second.get()));
        Duration::from_nanos(nanos)
    }
}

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
    /// The station must identify before it (spec §7).
    Unidentified,
    /// An identification was asked of a gate with no callsign.
    NoCallsign,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encrypted => f.write_str("encrypted traffic on an amateur channel"),
            Self::Unreadable => f.write_str("a packet that doesn't parse"),
            Self::TooLong { len } => write!(f, "a {len}-byte packet is too long"),
            Self::Backlog => f.write_str("too many frames already waiting"),
            Self::Airtime(error) => error.fmt(f),
            Self::Unidentified => f.write_str("the station hasn't identified"),
            Self::NoCallsign => f.write_str("no callsign to identify with"),
        }
    }
}

impl core::error::Error for Refusal {}

/// Decides, packet by packet, what a radio may send.
#[derive(Clone, Debug)]
pub struct TransmitGate {
    encryption: bool,
    airtime: AirtimeModel,
    link: HostLink,
    limiter: Option<DutyCycleLimiter>,
    /// When the last frame admitted must be over.
    free_at: Duration,
    /// How and when the station identifies, on an amateur channel.
    identifier: Option<Identifier>,
}

impl TransmitGate {
    /// A gate for a radio under `rules` (the region's for its channel, the
    /// transmit power already checked), whose frames take air as `airtime`
    /// says and cross `link` first, with no frames sent yet.
    ///
    /// # Errors
    ///
    /// [`LimitError`] if the region's airtime limit can't be set up.
    pub fn with(
        rules: RadioRules,
        airtime: AirtimeModel,
        link: HostLink,
    ) -> Result<Self, LimitError> {
        let limiter = rules
            .airtime
            .map(|limit| DutyCycleLimiter::new(limit, DUTY_HISTORY))
            .transpose()?;
        Ok(Self {
            encryption: rules.encryption,
            airtime,
            link,
            limiter,
            free_at: Duration::ZERO,
            identifier: None,
        })
    }

    /// The same gate, which sends no packet until the station has
    /// identified with `identification`'s callsign, nor one that would end
    /// more than its interval after it last did, so the next can follow in
    /// time (spec §7). Its callers give one for an amateur channel only, and
    /// refuse amateur use without one. Given to a gate that has already
    /// sent, it owes an identification at once.
    #[must_use]
    pub const fn identifying(mut self, identification: Identification) -> Self {
        let mut identifier = Identifier::new(identification);
        if !self.free_at.is_zero() {
            identifier.sent();
        }
        self.identifier = Some(identifier);
        self
    }

    /// When the radio is free again: when the last frame admitted must be
    /// over. A driver that admits a packet only from then, and writes it at
    /// once, is charged from when it really writes it.
    #[must_use]
    pub const fn free_at(&self) -> Duration {
        self.free_at
    }

    /// Admits `packet` at `now`, on the gate's own clock (for an RNode, the
    /// time since it was made), and says when to write it. A refused packet
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// [`Refusal`] says why it may not be sent, such as
    /// [`Refusal::Unidentified`] when the station must identify first.
    pub fn admit(&mut self, packet: &[u8], now: Duration) -> Result<Slot, Refusal> {
        self.airtime(packet.len())?;
        if !self.encryption {
            let parsed = Packet::parse(packet, MTU).map_err(|_| Refusal::Unreadable)?;
            if parsed.flags.carries_encryption() {
                return Err(Refusal::Encrypted);
            }
        }
        let slot = self.book(packet.len(), now, true)?;
        if let Some(identifier) = &mut self.identifier {
            identifier.sent();
        }
        Ok(slot)
    }

    /// Admits the station's identification at `now`, a frame that isn't a
    /// packet, charged its airtime like one, and returns it with its slot.
    /// A refused identification changes nothing.
    ///
    /// # Errors
    ///
    /// [`Refusal::NoCallsign`] for a gate that doesn't identify, or why the
    /// frame may not go now, as for a packet.
    pub fn identify(&mut self, now: Duration) -> Result<(Slot, [u8; CALLSIGN_FRAME_LEN]), Refusal> {
        let identification = self
            .identifier
            .map(|identifier| identifier.identification)
            .ok_or(Refusal::NoCallsign)?;
        let slot = self.book(CALLSIGN_FRAME_LEN, now, false)?;
        if let Some(identifier) = &mut self.identifier {
            identifier.identified(slot.start);
        }
        Ok((slot, identification.callsign().frame()))
    }

    /// Whether the station should identify at `now`: before a packet it
    /// has `queued` that could end past the interval since it last did, so
    /// the packet is never refused for want of one; or once the interval
    /// has passed and it has sent since. A quiet station stops identifying.
    /// The identification is booked like a packet, so a driver asks once the
    /// radio is free, as it does before a packet.
    #[must_use]
    pub fn wants_identification(&self, now: Duration, queued: bool) -> bool {
        let end = now.max(self.free_at).saturating_add(self.frame_time(MTU));
        self.identifier.is_some_and(|identifier| {
            (queued && identifier.needed_by(end))
                || identifier.next_due().is_some_and(|due| now >= due)
        })
    }

    /// Whether the interval holds an identification, `slack` for the driver
    /// to come back, and the longest packet after it, or the gate doesn't
    /// identify. If not, a driver would identify over and over and send
    /// nothing else, so its configuration is refused.
    #[must_use]
    pub fn identification_fits(&self, slack: Duration) -> bool {
        let needed = self
            .frame_time(CALLSIGN_FRAME_LEN)
            .saturating_add(slack)
            .saturating_add(self.frame_time(MTU));
        self.identifier
            .is_none_or(|identifier| needed <= identifier.identification.interval())
    }

    /// Takes the station as unidentified again, owing an identification
    /// before anything else and at the end: for an identification admitted
    /// but not written. Its airtime stays charged.
    pub const fn identification_lost(&mut self) {
        if let Some(identifier) = &mut self.identifier {
            *identifier = Identifier::new(identifier.identification);
            identifier.sent();
        }
    }

    /// The longest a frame of `len` bytes takes once handed over: the host
    /// link, the device's delay and its time on air.
    fn frame_time(&self, len: usize) -> Duration {
        self.airtime(len).map_or(Duration::MAX, |airtime| {
            airtime.saturating_add(self.link.start_delay(len))
        })
    }

    /// When the station must next identify though it sends nothing more,
    /// if it must.
    #[must_use]
    pub fn next_identification(&self) -> Option<Duration> {
        self.identifier.and_then(|identifier| identifier.next_due())
    }

    /// Whether the station has sent since it last identified, so must
    /// identify when it stops (spec §7).
    #[must_use]
    pub fn owes_identification(&self) -> bool {
        self.identifier
            .is_some_and(|identifier| identifier.sent_since)
    }

    /// Books a frame of `len` bytes at `now`, after the frames before, within
    /// the backlog and the airtime limit. A packet waits for the station to
    /// identify, where it must. A refused frame changes nothing.
    fn book(&mut self, len: usize, now: Duration, packet: bool) -> Result<Slot, Refusal> {
        let airtime = self.airtime(len)?;
        let start = now.max(self.free_at);
        if start.saturating_sub(now) > MAX_BACKLOG {
            return Err(Refusal::Backlog);
        }
        let end = start
            .saturating_add(self.link.start_delay(len))
            .saturating_add(airtime);
        let unidentified = self
            .identifier
            .is_some_and(|identifier| identifier.needed_by(end));
        if packet && unidentified {
            return Err(Refusal::Unidentified);
        }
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

    /// Time on air for a packet of `len` bytes.
    ///
    /// # Errors
    ///
    /// [`Refusal::TooLong`] above the MTU.
    pub fn airtime(&self, len: usize) -> Result<Duration, Refusal> {
        self.airtime.time_on_air(len)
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
