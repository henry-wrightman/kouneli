//! The path between two radios: loss, delay and a bounded in-flight queue.

use crate::clock::{ClockError, SimInstant};
use crate::config::{ConfigError, MAX_LINK_CAPACITY};
use crate::link::{Delivery, LinkStats, SendError, SendOutcome};
use crate::radio::{self, Radio};
use crate::rng::{Ppm, SimRng};
use core::cmp::Ordering;
use core::time::Duration;
use std::collections::{BinaryHeap, VecDeque};

/// Settings for a [`Channel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelConfig {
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

/// One direction between two [`Radio`]s. The sending radio decides when a
/// frame is on the air; the channel decides whether and when it arrives.
///
/// A channel does not remember its radios: pass the same sender and receiver
/// on every call. It does not check a LoRa radio's frame limit up front
/// either; a frame too long for the radio is refused when sent.
///
/// Every call takes the current simulated time, which must never be earlier
/// than a time already used by this channel or either radio. An earlier time
/// is refused with [`ClockError::Backwards`] rather than clamped: it means
/// the caller's clock is wrong, and quietly moving it would hide that.
#[derive(Debug)]
pub struct Channel {
    config: ChannelConfig,
    jitter_ns: u64,
    rng: SimRng,
    queue: BinaryHeap<InFlight>,
    /// When each lost frame leaves the air, oldest first.
    lost_on_air: VecDeque<SimInstant>,
    now: SimInstant,
    next_seq: u64,
    stats: LinkStats,
}

impl Channel {
    /// A channel with `config`, drawing loss and jitter from `rng`.
    pub fn new(config: ChannelConfig, rng: SimRng) -> Result<Self, ConfigError> {
        let cap = config.capacity;
        if cap == 0 || cap > MAX_LINK_CAPACITY {
            return Err(ConfigError::Capacity {
                requested: cap,
                max: MAX_LINK_CAPACITY,
            });
        }
        let jitter_ns = u64::try_from(config.jitter.as_nanos()).map_err(|_| ConfigError::Jitter)?;
        Ok(Self {
            config,
            jitter_ns,
            rng,
            queue: BinaryHeap::with_capacity(cap),
            lost_on_air: VecDeque::with_capacity(cap),
            now: SimInstant::ZERO,
            next_seq: 0,
            stats: LinkStats::default(),
        })
    }

    /// Sends `frame` at `now` from `tx` to `rx`. A refused frame changes
    /// nothing but the counters and the latest time used.
    pub fn send(
        &mut self,
        tx: &mut Radio,
        rx: &mut Radio,
        now: SimInstant,
        frame: Vec<u8>,
    ) -> Result<SendOutcome, SendError> {
        self.transmit(tx, Some(rx), now, frame)
    }

    /// [`send`](Self::send), with no receiving radio to keep busy.
    pub(crate) fn transmit(
        &mut self,
        tx: &mut Radio,
        mut rx: Option<&mut Radio>,
        now: SimInstant,
        frame: Vec<u8>,
    ) -> Result<SendOutcome, SendError> {
        radio::check_time(self.now, now)
            .and_then(|()| tx.check_time(now))
            .and_then(|()| rx.as_deref().map_or(Ok(()), |r| r.check_time(now)))
            .map_err(SendError::Clock)?;
        self.advance(now);
        tx.advance(now);
        if let Some(r) = rx.as_deref_mut() {
            r.advance(now);
        }
        let (tx_start, tx_end) = self.admit(tx, frame.len()).inspect_err(|e| {
            self.count(*e);
            tx.count(*e);
        })?;
        if self.rng.chance(self.config.loss) {
            return Ok(self.lose(tx_start, tx_end));
        }
        if !rx.is_none_or(|r| r.try_receive(tx_start, tx_end)) {
            let missed = &mut self.stats.missed_by_receiver;
            *missed = missed.saturating_add(1);
            return Ok(self.lose(tx_start, tx_end));
        }
        Ok(self.schedule(tx_start, tx_end, frame))
    }

    /// Checks size, queue space, the radio and the delivery time, and puts
    /// the frame on the air. Nothing changes unless every check passes.
    fn admit(&self, tx: &mut Radio, len: usize) -> Result<(SimInstant, SimInstant), SendError> {
        let max = self.config.max_frame_bytes;
        if len > max {
            return Err(SendError::FrameTooLarge { len, max });
        }
        if self.in_flight() >= self.config.capacity {
            return Err(SendError::QueueFull);
        }
        let (tx_start, tx_end) = tx.plan(len)?;
        let longest_delay = self.config.base_delay.checked_add(self.config.jitter);
        longest_delay
            .and_then(|d| tx_end.checked_add(d))
            .ok_or(SendError::TimeOverflow)?;
        tx.commit(tx_start, tx_end)?;
        Ok((tx_start, tx_end))
    }

    /// Records a frame that used airtime but will never arrive.
    fn lose(&mut self, tx_start: SimInstant, tx_end: SimInstant) -> SendOutcome {
        self.lost_on_air.push_back(tx_end);
        self.stats.lost = self.stats.lost.saturating_add(1);
        SendOutcome::Lost { tx_start, tx_end }
    }

    fn schedule(
        &mut self,
        tx_start: SimInstant,
        tx_end: SimInstant,
        frame: Vec<u8>,
    ) -> SendOutcome {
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
        SendOutcome::Scheduled {
            tx_start,
            tx_end,
            deliver_at,
        }
    }

    /// Moves to `now` and frees the slots of lost frames off the air by then.
    fn advance(&mut self, now: SimInstant) {
        self.now = now;
        while self.lost_on_air.front().is_some_and(|end| *end <= now) {
            self.lost_on_air.pop_front();
        }
    }

    fn count(&mut self, error: SendError) {
        let counter = match error {
            SendError::FrameTooLarge { .. } => &mut self.stats.too_large,
            SendError::QueueFull => &mut self.stats.queue_full,
            SendError::TxQueueFull => &mut self.stats.tx_queue_full,
            SendError::DutyCycle(_) => &mut self.stats.duty_cycle_refused,
            SendError::TimeOverflow | SendError::Clock(_) => return,
        };
        *counter = counter.saturating_add(1);
    }

    /// The next frame that has arrived at `rx` by `now`, earliest first.
    pub fn poll(
        &mut self,
        rx: &mut Radio,
        now: SimInstant,
    ) -> Result<Option<Delivery>, ClockError> {
        rx.check_time(now)?;
        let delivery = self.take(now)?;
        rx.advance(now);
        Ok(delivery)
    }

    /// [`poll`](Self::poll), with no receiving radio to move in time.
    pub(crate) fn take(&mut self, now: SimInstant) -> Result<Option<Delivery>, ClockError> {
        radio::check_time(self.now, now)?;
        self.advance(now);
        if self.queue.peek().is_none_or(|f| f.deliver_at > now) {
            return Ok(None);
        }
        let Some(f) = self.queue.pop() else {
            return Ok(None);
        };
        self.stats.delivered = self.stats.delivered.saturating_add(1);
        Ok(Some(Delivery {
            at: f.deliver_at,
            frame: f.frame,
        }))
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

    /// The latest time a `send` or `poll` used.
    #[must_use]
    pub const fn now(&self) -> SimInstant {
        self.now
    }

    /// Counters so far.
    #[must_use]
    pub const fn stats(&self) -> LinkStats {
        self.stats
    }
}
