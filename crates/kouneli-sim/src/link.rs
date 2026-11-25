//! One direction of a simulated link with a transmitter of its own, and the
//! outcomes and errors shared with [`Channel`].

use crate::channel::{Channel, ChannelConfig};
use crate::clock::{ClockError, SimInstant};
use crate::config::ConfigError;
use crate::duty::{DutyCycleError, DutyCycleLimit};
use crate::radio::{Radio, RadioConfig};
use crate::rng::{Ppm, SimRng};
use core::fmt;
use core::time::Duration;
use kouneli_iface::radio::{LoraParams, MAX_LORA_PAYLOAD};

/// Settings for a [`Link`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkConfig {
    /// Most frames in flight, 1 to [`MAX_LINK_CAPACITY`]: frames waiting to
    /// transmit or propagating, plus lost frames still on the air. Frames
    /// beyond this are refused and counted.
    ///
    /// [`MAX_LINK_CAPACITY`]: crate::MAX_LINK_CAPACITY
    pub capacity: usize,
    /// Largest frame accepted, in bytes.
    pub max_frame_bytes: usize,
    /// Probability that a transmitted frame is lost.
    pub loss: Ppm,
    /// Delay after transmission ends before the frame arrives.
    pub base_delay: Duration,
    /// Extra delay drawn uniformly from `0..=jitter` for each frame. Jitter
    /// can reorder frames, even on a LoRa link.
    pub jitter: Duration,
    /// LoRa modem settings. When set, frames take time on air and are sent
    /// one at a time; when not, transmission is instant.
    pub lora: Option<LoraParams>,
    /// Duty-cycle limit on airtime.
    pub duty_cycle: Option<DutyCycleLimit>,
}

impl LinkConfig {
    /// A lossless, instant link with the given queue and frame limits.
    #[must_use]
    pub const fn new(capacity: usize, max_frame_bytes: usize) -> Self {
        Self {
            capacity,
            max_frame_bytes,
            loss: Ppm::ZERO,
            base_delay: Duration::ZERO,
            jitter: Duration::ZERO,
            lora: None,
            duty_cycle: None,
        }
    }

    /// The loss, delay and queue settings.
    #[must_use]
    pub const fn channel(&self) -> ChannelConfig {
        ChannelConfig {
            capacity: self.capacity,
            max_frame_bytes: self.max_frame_bytes,
            loss: self.loss,
            base_delay: self.base_delay,
            jitter: self.jitter,
        }
    }

    /// The transmitter settings. Its queue holds as many frames as the link.
    #[must_use]
    pub const fn radio(&self) -> RadioConfig {
        RadioConfig {
            tx_capacity: self.capacity,
            lora: self.lora,
            duty_cycle: self.duty_cycle,
        }
    }
}

/// What happened to a frame that was put on the air.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    /// The frame will arrive at `deliver_at`.
    Scheduled {
        /// When transmission starts.
        tx_start: SimInstant,
        /// When transmission ends.
        tx_end: SimInstant,
        /// When the frame can be polled at the far end.
        deliver_at: SimInstant,
    },
    /// The frame used airtime but will never arrive.
    Lost {
        /// When transmission starts.
        tx_start: SimInstant,
        /// When transmission ends.
        tx_end: SimInstant,
    },
}

/// Why a frame was refused before it was put on the air.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The frame is longer than the link's limit.
    FrameTooLarge {
        /// Frame length in bytes.
        len: usize,
        /// [`LinkConfig::max_frame_bytes`], or the radio's
        /// [`MAX_LORA_PAYLOAD`](crate::MAX_LORA_PAYLOAD) if that is smaller.
        max: usize,
    },
    /// The in-flight queue is at capacity.
    QueueFull,
    /// The sending radio's transmit queue is at capacity.
    TxQueueFull,
    /// The duty-cycle limiter refused the transmission.
    DutyCycle(DutyCycleError),
    /// Simulated time would overflow.
    TimeOverflow,
    /// `now` is earlier than a time already used.
    Clock(ClockError),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameTooLarge { len, max } => write!(f, "frame of {len} bytes exceeds {max}"),
            Self::QueueFull => f.write_str("link queue is full"),
            Self::TxQueueFull => f.write_str("radio transmit queue is full"),
            Self::DutyCycle(e) => write!(f, "{e}"),
            Self::TimeOverflow => f.write_str("simulated time overflowed"),
            Self::Clock(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for SendError {}

/// A frame that arrived at the far end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    /// When it arrived.
    pub at: SimInstant,
    /// The frame's bytes.
    pub frame: Vec<u8>,
}

/// Counters for everything a link or channel did. They saturate rather than
/// wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkStats {
    /// Frames scheduled for delivery.
    pub scheduled: u64,
    /// Frames transmitted and lost, for any reason.
    pub lost: u64,
    /// Of the lost frames, those the receiving radio missed because it was
    /// transmitting.
    pub missed_by_receiver: u64,
    /// Frames handed out by `poll`.
    pub delivered: u64,
    /// Frames refused because the queue was full.
    pub queue_full: u64,
    /// Frames refused because the sending radio's queue was full.
    pub tx_queue_full: u64,
    /// Frames refused by the duty-cycle limiter.
    pub duty_cycle_refused: u64,
    /// Frames refused for being too large.
    pub too_large: u64,
}

/// One direction of a point-to-point link with its own transmitter.
///
/// The transmitter and duty-cycle limit belong to this one direction. When a
/// radio sends to several peers, or both ways, use a [`Radio`] per interface
/// and a [`Channel`] per direction instead, so they share one transmitter.
/// Times must not go backwards; see [`Channel`].
#[derive(Debug)]
pub struct Link {
    channel: Channel,
    radio: Radio,
}

impl Link {
    /// A link with `config`, drawing loss and jitter from `rng`.
    pub fn new(config: LinkConfig, rng: SimRng) -> Result<Self, ConfigError> {
        let channel = Channel::new(config.channel(), rng)?;
        if config.lora.is_some() && config.max_frame_bytes > MAX_LORA_PAYLOAD {
            let requested = config.max_frame_bytes;
            return Err(ConfigError::FrameLimit {
                requested,
                max: MAX_LORA_PAYLOAD,
            });
        }
        let radio = Radio::new(config.radio())?;
        Ok(Self { channel, radio })
    }

    /// Sends `frame` at `now`. Transmission starts once earlier frames have
    /// left the air. A refused frame changes nothing but the counters and the
    /// latest time used.
    pub fn send(&mut self, now: SimInstant, frame: Vec<u8>) -> Result<SendOutcome, SendError> {
        self.channel.transmit(&mut self.radio, None, now, frame)
    }

    /// The next frame that has arrived by `now`, earliest first.
    pub fn poll(&mut self, now: SimInstant) -> Result<Option<Delivery>, ClockError> {
        self.channel.take(now)
    }

    /// When the next frame arrives, so a simulation can advance its clock.
    #[must_use]
    pub fn next_delivery_at(&self) -> Option<SimInstant> {
        self.channel.next_delivery_at()
    }

    /// Frames holding queue space: those not yet polled, plus lost frames
    /// that were still on the air at the last `send` or `poll`.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.channel.in_flight()
    }

    /// When the transmitter is next free.
    #[must_use]
    pub fn busy_until(&self) -> SimInstant {
        self.radio.busy_until()
    }

    /// Counters so far.
    #[must_use]
    pub const fn stats(&self) -> LinkStats {
        self.channel.stats()
    }
}
