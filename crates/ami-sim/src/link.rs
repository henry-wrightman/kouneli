//! One direction of a simulated link: loss, delay, airtime and a bounded
//! in-flight queue.

use crate::clock::SimInstant;
use crate::config::{ConfigError, MAX_LINK_CAPACITY};
use crate::duty::{DutyCycleError, DutyCycleLimit, DutyCycleLimiter};
use crate::lora::{LoraParams, MAX_LORA_PAYLOAD};
use crate::rng::{Ppm, SimRng};
use core::cmp::Ordering;
use core::fmt;
use core::time::Duration;
use std::collections::{BinaryHeap, VecDeque};

/// Settings for a [`Link`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkConfig {
    /// Most frames in flight, 1 to [`MAX_LINK_CAPACITY`]: frames waiting to
    /// transmit or propagating, plus lost frames still on the air. Frames
    /// beyond this are refused and counted.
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
        /// [`LinkConfig::max_frame_bytes`].
        max: usize,
    },
    /// The in-flight queue is at capacity.
    QueueFull,
    /// The duty-cycle limiter refused the transmission.
    DutyCycle(DutyCycleError),
    /// Simulated time would overflow.
    TimeOverflow,
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameTooLarge { len, max } => write!(f, "frame of {len} bytes exceeds {max}"),
            Self::QueueFull => f.write_str("link queue is full"),
            Self::DutyCycle(e) => write!(f, "{e}"),
            Self::TimeOverflow => f.write_str("simulated time overflowed"),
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

/// Counters for everything a link did. They saturate rather than wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkStats {
    /// Frames scheduled for delivery.
    pub scheduled: u64,
    /// Frames transmitted and lost.
    pub lost: u64,
    /// Frames handed out by [`Link::poll`].
    pub delivered: u64,
    /// Frames refused because the queue was full.
    pub queue_full: u64,
    /// Frames refused by the duty-cycle limiter.
    pub duty_cycle_refused: u64,
    /// Frames refused for being too large.
    pub too_large: u64,
}

/// A frame waiting to be delivered, ordered so the earliest pops first.
#[derive(Debug)]
struct InFlight {
    deliver_at: SimInstant,
    seq: u64,
    frame: Vec<u8>,
}

impl InFlight {
    fn key(&self) -> (SimInstant, u64) {
        (self.deliver_at, self.seq)
    }
}

impl PartialEq for InFlight {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for InFlight {}

impl PartialOrd for InFlight {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for InFlight {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reversed: `BinaryHeap` is a max-heap and the earliest must win.
        other.key().cmp(&self.key())
    }
}

/// One direction of a point-to-point link.
///
/// The transmitter and duty-cycle limit belong to this one direction. A
/// shared, half-duplex radio (both directions, or several peers) is not
/// modelled yet.
#[derive(Debug)]
pub struct Link {
    config: LinkConfig,
    jitter_ns: u64,
    rng: SimRng,
    duty: Option<DutyCycleLimiter>,
    queue: BinaryHeap<InFlight>,
    /// When each lost frame leaves the air, oldest first.
    lost_on_air: VecDeque<SimInstant>,
    busy_until: SimInstant,
    next_seq: u64,
    stats: LinkStats,
}

impl Link {
    /// A link with `config`, drawing loss and jitter from `rng`.
    pub fn new(config: LinkConfig, rng: SimRng) -> Result<Self, ConfigError> {
        let cap = config.capacity;
        if cap == 0 || cap > MAX_LINK_CAPACITY {
            return Err(ConfigError::Capacity {
                requested: cap,
                max: MAX_LINK_CAPACITY,
            });
        }
        if config.lora.is_some() && config.max_frame_bytes > MAX_LORA_PAYLOAD {
            let requested = config.max_frame_bytes;
            return Err(ConfigError::FrameLimit {
                requested,
                max: MAX_LORA_PAYLOAD,
            });
        }
        let jitter_ns = u64::try_from(config.jitter.as_nanos()).map_err(|_| ConfigError::Jitter)?;
        let duty = config.duty_cycle.map(DutyCycleLimiter::new).transpose()?;
        Ok(Self {
            config,
            jitter_ns,
            rng,
            duty,
            queue: BinaryHeap::with_capacity(cap),
            lost_on_air: VecDeque::with_capacity(cap),
            busy_until: SimInstant::ZERO,
            next_seq: 0,
            stats: LinkStats::default(),
        })
    }

    /// Sends `frame` at `now`. Transmission starts once earlier frames have
    /// left the air. A refused frame changes nothing but the counters.
    pub fn send(&mut self, now: SimInstant, frame: Vec<u8>) -> Result<SendOutcome, SendError> {
        let (tx_start, tx_end) = self
            .admit(now, frame.len())
            .inspect_err(|e| self.count(*e))?;
        self.busy_until = tx_end;
        if self.rng.chance(self.config.loss) {
            self.lost_on_air.push_back(tx_end);
            self.stats.lost = self.stats.lost.saturating_add(1);
            return Ok(SendOutcome::Lost { tx_start, tx_end });
        }
        let jitter = Duration::from_nanos(self.rng.at_most(self.jitter_ns));
        // `admit` checked that the longest possible delay fits.
        let deliver_at = tx_end
            .checked_add(self.config.base_delay.saturating_add(jitter))
            .unwrap_or(tx_end);
        let seq = self.next_seq;
        // Wrapping only matters after 2^64 frames, and then only for ties.
        self.next_seq = seq.wrapping_add(1);
        self.queue.push(InFlight {
            deliver_at,
            seq,
            frame,
        });
        self.stats.scheduled = self.stats.scheduled.saturating_add(1);
        Ok(SendOutcome::Scheduled {
            tx_start,
            tx_end,
            deliver_at,
        })
    }

    /// Checks size, queue space, time and duty cycle, and returns when the
    /// frame would be on the air. Nothing changes unless every check passes;
    /// then the airtime is recorded with the duty-cycle limiter.
    fn admit(
        &mut self,
        now: SimInstant,
        len: usize,
    ) -> Result<(SimInstant, SimInstant), SendError> {
        let max = self.config.max_frame_bytes;
        if len > max {
            return Err(SendError::FrameTooLarge { len, max });
        }
        self.forget_lost_before(now);
        if self.in_flight() >= self.config.capacity {
            return Err(SendError::QueueFull);
        }
        let airtime = match self.config.lora {
            // `len` is at most 255 here, so the LoRa limit cannot fail.
            Some(lora) => lora
                .time_on_air(len)
                .map_err(|_| SendError::FrameTooLarge { len, max })?,
            None => Duration::ZERO,
        };
        let tx_start = now.max(self.busy_until);
        let tx_end = tx_start
            .checked_add(airtime)
            .ok_or(SendError::TimeOverflow)?;
        let longest_delay = self.config.base_delay.checked_add(self.config.jitter);
        longest_delay
            .and_then(|d| tx_end.checked_add(d))
            .ok_or(SendError::TimeOverflow)?;
        if let Some(duty) = self.duty.as_mut() {
            duty.try_transmit(tx_start, tx_end)
                .map_err(SendError::DutyCycle)?;
        }
        Ok((tx_start, tx_end))
    }

    /// Frees the slots of lost frames that have left the air by `now`.
    fn forget_lost_before(&mut self, now: SimInstant) {
        while self.lost_on_air.front().is_some_and(|end| *end <= now) {
            self.lost_on_air.pop_front();
        }
    }

    fn count(&mut self, error: SendError) {
        let counter = match error {
            SendError::FrameTooLarge { .. } => &mut self.stats.too_large,
            SendError::QueueFull => &mut self.stats.queue_full,
            SendError::DutyCycle(_) => &mut self.stats.duty_cycle_refused,
            SendError::TimeOverflow => return,
        };
        *counter = counter.saturating_add(1);
    }

    /// The next frame that has arrived by `now`, earliest first.
    pub fn poll(&mut self, now: SimInstant) -> Option<Delivery> {
        self.forget_lost_before(now);
        if self.queue.peek().is_none_or(|f| f.deliver_at > now) {
            return None;
        }
        let f = self.queue.pop()?;
        self.stats.delivered = self.stats.delivered.saturating_add(1);
        Some(Delivery {
            at: f.deliver_at,
            frame: f.frame,
        })
    }

    /// When the next frame arrives, so a simulation can advance its clock.
    #[must_use]
    pub fn next_delivery_at(&self) -> Option<SimInstant> {
        self.queue.peek().map(|f| f.deliver_at)
    }

    /// Frames holding queue space: those not yet polled, plus lost frames
    /// that were still on the air at the last `send` or `poll`.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.queue.len().saturating_add(self.lost_on_air.len())
    }

    /// When the transmitter is next free.
    #[must_use]
    pub const fn busy_until(&self) -> SimInstant {
        self.busy_until
    }

    /// Counters so far.
    #[must_use]
    pub const fn stats(&self) -> LinkStats {
        self.stats
    }
}
