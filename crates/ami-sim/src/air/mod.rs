//! A shared LoRa channel (decision register D82): every radio on it uses the
//! same modem settings, one transmission reaches every radio in range, and
//! frames that overlap at a receiver are both lost.
//!
//! The model is causal. A radio decides to start only when its frame is next
//! and its access rule allows, from what is on the air at that moment, never
//! from frames still queued elsewhere. So it uses the idle gaps a
//! [`Radio`](crate::Radio) on a point-to-point [`Channel`](crate::Channel)
//! waits through.
//!
//! Simplifications, each stated in D82:
//!
//! - **No capture.** Two frames that overlap at a receiver are both lost,
//!   however different their strengths. This overstates collisions.
//! - **Range is a yes or no per pair, the same both ways,** with a loss
//!   probability that stands for fading. A frame lost to fading still
//!   occupies the receiver and still collides.
//! - **No propagation delay, and carrier sense is instant:** a listening
//!   radio senses a frame from the moment it starts, but not one starting at
//!   the same instant as its own.

mod step;

use crate::clock::{ClockError, SimInstant};
use crate::config::{ConfigError, MAX_LINK_CAPACITY};
use crate::duty::{DutyCycleLimit, DutyCycleLimiter};
use crate::link::SendError;
use crate::rng::{Ppm, SimRng};
use ami_iface::radio::{LoraParams, MAX_LORA_PAYLOAD};
use core::fmt;
use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};

/// Most radios on one [`Air`].
pub const MAX_RADIOS: usize = 64;

/// One radio on an [`Air`], valid only on the channel that made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RadioId(usize);

/// When a radio with a frame ready may start sending it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// At once, whatever is on the air (pure ALOHA).
    Aloha,
    /// Only when it senses nothing on the air. Otherwise it waits until what
    /// it senses has ended, plus a random whole number of slots from 0 to
    /// `max_backoff_slots`, and listens again.
    ListenFirst {
        /// One backoff slot.
        slot: Duration,
        /// Most slots it waits after the channel clears.
        max_backoff_slots: u32,
    },
}

/// Settings for an [`Air`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AirConfig {
    /// The modem settings every radio on the channel uses.
    pub lora: LoraParams,
    /// The access rule every radio follows.
    pub access: Access,
}

/// Settings for one radio on an [`Air`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AirRadioConfig {
    /// Most frames waiting or on the air, 1 to [`MAX_LINK_CAPACITY`].
    pub tx_capacity: usize,
    /// Most frames heard and not yet polled, 1 to [`MAX_LINK_CAPACITY`].
    pub rx_capacity: usize,
    /// Duty-cycle limit on the radio's airtime. A frame that would break it
    /// is dropped when it would have started.
    pub duty_cycle: Option<DutyCycleLimit>,
}

impl AirRadioConfig {
    /// A radio with these queue limits and no duty-cycle limit.
    #[must_use]
    pub const fn new(tx_capacity: usize, rx_capacity: usize) -> Self {
        Self {
            tx_capacity,
            rx_capacity,
            duty_cycle: None,
        }
    }
}

/// Counters for one radio on an [`Air`]. They saturate rather than wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AirStats {
    /// Frames it put on the air.
    pub transmitted: u64,
    /// Total time it spent transmitting.
    pub airtime: Duration,
    /// Frames refused because its transmit queue was full.
    pub queue_full: u64,
    /// Frames dropped by its duty-cycle limit, including when the limiter's
    /// history is full.
    pub duty_cycle_refused: u64,
    /// Frames dropped because they would have ended past the end of
    /// simulated time.
    pub time_overflow: u64,
    /// Times it sensed the channel busy and waited.
    pub deferred: u64,
    /// Frames it heard and kept in its inbox.
    pub heard: u64,
    /// Frames lost at it because another frame overlapped them.
    pub collided: u64,
    /// Frames lost at it because it was transmitting.
    pub missed_while_transmitting: u64,
    /// Frames lost at it to fading.
    pub lost: u64,
    /// Frames it heard but dropped because its inbox was full.
    pub inbox_full: u64,
}

/// A frame a radio heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    /// When it ended, which is when it arrived.
    pub at: SimInstant,
    /// The radio that sent it.
    pub from: RadioId,
    /// Its bytes.
    pub frame: Vec<u8>,
}

/// Why a call on an [`Air`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AirError {
    /// The radio isn't on this channel.
    UnknownRadio,
    /// The channel already has [`MAX_RADIOS`] radios.
    TooManyRadios,
    /// A radio's settings were out of range.
    Config(ConfigError),
    /// The frame was refused before it was queued.
    Send(SendError),
    /// The time is earlier than one already used.
    Clock(ClockError),
}

impl fmt::Display for AirError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRadio => f.write_str("the radio isn't on this channel"),
            Self::TooManyRadios => write!(f, "the channel already has {MAX_RADIOS} radios"),
            Self::Config(e) => write!(f, "{e}"),
            Self::Send(e) => write!(f, "{e}"),
            Self::Clock(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for AirError {}

/// One radio's state.
#[derive(Debug)]
struct Station {
    config: AirRadioConfig,
    duty: Option<DutyCycleLimiter>,
    queue: VecDeque<Vec<u8>>,
    /// The radios it hears, with the loss on each.
    hears: BTreeMap<RadioId, Ppm>,
    transmitting: bool,
    /// When it may next try to start.
    ready_at: SimInstant,
    inbox: VecDeque<Heard>,
    stats: AirStats,
}

/// A shared channel and the radios on it. Every call takes the current
/// simulated time, which must never be earlier than one already used.
#[derive(Debug)]
pub struct Air {
    config: AirConfig,
    rng: SimRng,
    now: SimInstant,
    stations: Vec<Station>,
    on_air: Vec<step::Airing>,
}

impl Air {
    /// An empty channel, drawing loss and backoff from `rng`.
    #[must_use]
    pub const fn new(config: AirConfig, rng: SimRng) -> Self {
        Self {
            config,
            rng,
            now: SimInstant::ZERO,
            stations: Vec::new(),
            on_air: Vec::new(),
        }
    }

    /// Adds a radio, in range of nothing yet.
    pub fn add_radio(&mut self, config: AirRadioConfig) -> Result<RadioId, AirError> {
        if self.stations.len() >= MAX_RADIOS {
            return Err(AirError::TooManyRadios);
        }
        for requested in [config.tx_capacity, config.rx_capacity] {
            if requested == 0 || requested > MAX_LINK_CAPACITY {
                let max = MAX_LINK_CAPACITY;
                return Err(AirError::Config(ConfigError::Capacity { requested, max }));
            }
        }
        let duty = config.duty_cycle.map(DutyCycleLimiter::new).transpose();
        let id = RadioId(self.stations.len());
        self.stations.push(Station {
            config,
            duty: duty.map_err(AirError::Config)?,
            queue: VecDeque::new(),
            hears: BTreeMap::new(),
            transmitting: false,
            ready_at: SimInstant::ZERO,
            inbox: VecDeque::new(),
            stats: AirStats::default(),
        });
        Ok(id)
    }

    /// Puts `a` and `b` in range of each other with `loss`, or out of range
    /// with `None`, from the next frame that starts. False if either radio
    /// isn't on this channel, or they are the same radio.
    pub fn set_range(&mut self, a: RadioId, b: RadioId, loss: Option<Ppm>) -> bool {
        if a == b || self.station(a).is_none() || self.station(b).is_none() {
            return false;
        }
        for (one, other) in [(a, b), (b, a)] {
            if let Some(station) = self.stations.get_mut(one.0) {
                match loss {
                    Some(loss) => station.hears.insert(other, loss),
                    None => station.hears.remove(&other),
                };
            }
        }
        true
    }

    /// Queues `frame` on `from` at `now`; it starts when its turn comes and
    /// the access rule allows. A frame the duty-cycle limit refuses is
    /// accepted here and dropped when it would have started, as
    /// [`AirStats::duty_cycle_refused`] counts.
    pub fn send(&mut self, from: RadioId, now: SimInstant, frame: Vec<u8>) -> Result<(), AirError> {
        self.station(from).ok_or(AirError::UnknownRadio)?;
        self.advance(now)?;
        let len = frame.len();
        let too_large = SendError::FrameTooLarge {
            len,
            max: MAX_LORA_PAYLOAD,
        };
        self.config
            .lora
            .time_on_air(len)
            .map_err(|_| AirError::Send(too_large))?;
        let station = self
            .stations
            .get_mut(from.0)
            .ok_or(AirError::UnknownRadio)?;
        let held = station
            .queue
            .len()
            .saturating_add(usize::from(station.transmitting));
        if held >= station.config.tx_capacity {
            let full = &mut station.stats.queue_full;
            *full = full.saturating_add(1);
            return Err(AirError::Send(SendError::TxQueueFull));
        }
        station.queue.push_back(frame);
        self.run_until(now);
        Ok(())
    }

    /// Runs the channel up to `now`.
    pub fn advance(&mut self, now: SimInstant) -> Result<(), AirError> {
        crate::radio::check_time(self.now, now).map_err(AirError::Clock)?;
        self.run_until(now);
        Ok(())
    }

    /// The next frame `rx` heard by `now`, earliest first.
    pub fn poll(&mut self, rx: RadioId, now: SimInstant) -> Result<Option<Heard>, AirError> {
        self.station(rx).ok_or(AirError::UnknownRadio)?;
        self.advance(now)?;
        let station = self.stations.get_mut(rx.0).ok_or(AirError::UnknownRadio)?;
        Ok(station.inbox.pop_front())
    }

    /// The latest time a call used.
    #[must_use]
    pub const fn now(&self) -> SimInstant {
        self.now
    }

    /// The radio's counters, if it is on this channel.
    #[must_use]
    pub fn stats(&self, id: RadioId) -> Option<AirStats> {
        self.station(id).map(|s| s.stats)
    }

    fn station(&self, id: RadioId) -> Option<&Station> {
        self.stations.get(id.0)
    }
}
