//! One interface's half-duplex radio, shared by every channel it sends or
//! receives on (spec §7 radio limits, invariants RADIO-1 and RES-1).
//!
//! The radio owns the transmitter, so frames to every peer, in either
//! direction, queue behind one another and one duty-cycle limit covers all of
//! their airtime. It cannot transmit and receive at once: it misses a frame
//! that arrives while it is transmitting, and it does not start transmitting
//! until every frame it is due to hear has ended. Whichever was scheduled
//! first wins.
//!
//! Two simplifications, both on the safe side of the radio limits:
//!
//! - A radio due to hear a frame later, say behind the sender's backlog,
//!   waits for it even if a transmission would fit in the idle gap before
//!   it. This can understate throughput and overstate latency.
//! - Frames from different senders that overlap at one receiver do not
//!   collide; each is heard.
//!
//! [`Air`](crate::Air) models a shared channel without either.

use crate::clock::{ClockError, SimInstant};
use crate::config::{ConfigError, MAX_LINK_CAPACITY};
use crate::duty::{DutyCycleLimit, DutyCycleLimiter};
use crate::link::SendError;
use core::time::Duration;
use kouneli_iface::radio::{LoraParams, MAX_LORA_PAYLOAD};
use std::collections::VecDeque;

/// Settings for a [`Radio`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RadioConfig {
    /// Most transmissions waiting or on the air at once, 1 to
    /// [`MAX_LINK_CAPACITY`]. Frames beyond this are refused and counted.
    pub tx_capacity: usize,
    /// LoRa modem settings. When set, frames take time on air and are sent
    /// one at a time; when not, transmission is instant and never blocks
    /// reception.
    pub lora: Option<LoraParams>,
    /// Duty-cycle limit on this radio's airtime, summed over every peer and
    /// direction it sends to.
    pub duty_cycle: Option<DutyCycleLimit>,
}

impl RadioConfig {
    /// An instant radio with no duty-cycle limit.
    #[must_use]
    pub const fn new(tx_capacity: usize) -> Self {
        Self {
            tx_capacity,
            lora: None,
            duty_cycle: None,
        }
    }
}

/// Counters for everything a radio did. They saturate rather than wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RadioStats {
    /// Frames put on the air.
    pub transmitted: u64,
    /// Total time spent transmitting.
    pub airtime: Duration,
    /// Frames refused by the duty-cycle limiter.
    pub duty_cycle_refused: u64,
    /// Frames refused because the transmit queue was full.
    pub tx_queue_full: u64,
    /// Frames this radio missed because it was transmitting.
    pub missed_while_transmitting: u64,
}

/// A half-duplex radio: one transmitter and one receiver that can't be used
/// at the same time. Pass it to [`Channel::send`](crate::Channel::send) as
/// the sender or the receiver.
#[derive(Debug)]
pub struct Radio {
    config: RadioConfig,
    duty: Option<DutyCycleLimiter>,
    /// The latest time any call has used. Time never goes back from here.
    now: SimInstant,
    /// Transmissions that end after `now`, as (start, end), in order.
    pending: VecDeque<(SimInstant, SimInstant)>,
    tx_busy_until: SimInstant,
    rx_busy_until: SimInstant,
    stats: RadioStats,
}

impl Radio {
    /// A radio with `config` that has not transmitted yet.
    pub fn new(config: RadioConfig) -> Result<Self, ConfigError> {
        let cap = config.tx_capacity;
        if cap == 0 || cap > MAX_LINK_CAPACITY {
            return Err(ConfigError::Capacity {
                requested: cap,
                max: MAX_LINK_CAPACITY,
            });
        }
        let duty = config.duty_cycle.map(DutyCycleLimiter::new).transpose()?;
        Ok(Self {
            config,
            duty,
            now: SimInstant::ZERO,
            pending: VecDeque::with_capacity(cap),
            tx_busy_until: SimInstant::ZERO,
            rx_busy_until: SimInstant::ZERO,
            stats: RadioStats::default(),
        })
    }

    /// The latest time used by a send or poll this radio took part in, as
    /// sender or receiver, including refused sends.
    #[must_use]
    pub const fn now(&self) -> SimInstant {
        self.now
    }

    /// When the radio is next free to start transmitting: after its own
    /// transmissions and every frame it is due to hear.
    #[must_use]
    pub fn busy_until(&self) -> SimInstant {
        self.tx_busy_until.max(self.rx_busy_until)
    }

    /// Transmissions not over at [`now`](Self::now), as of the last send.
    #[must_use]
    pub fn pending_tx(&self) -> usize {
        self.pending.len()
    }

    /// Counters so far.
    #[must_use]
    pub const fn stats(&self) -> RadioStats {
        self.stats
    }

    /// Refuses a time earlier than one already used.
    pub(crate) fn check_time(&self, now: SimInstant) -> Result<(), ClockError> {
        check_time(self.now, now)
    }

    /// Moves to `now`, which [`check_time`](Self::check_time) accepted, and
    /// forgets transmissions over by then.
    pub(crate) fn advance(&mut self, now: SimInstant) {
        self.now = now;
        while self.pending.front().is_some_and(|(_, end)| *end <= now) {
            self.pending.pop_front();
        }
    }

    /// When a frame of `len` bytes sent now would be on the air. Changes
    /// nothing.
    pub(crate) fn plan(&self, len: usize) -> Result<(SimInstant, SimInstant), SendError> {
        if self.pending.len() >= self.config.tx_capacity {
            return Err(SendError::TxQueueFull);
        }
        let airtime = match self.config.lora {
            Some(lora) => lora
                .time_on_air(len)
                .map_err(|_| SendError::FrameTooLarge {
                    len,
                    max: MAX_LORA_PAYLOAD,
                })?,
            None => Duration::ZERO,
        };
        let start = self.now.max(self.busy_until());
        let end = start.checked_add(airtime).ok_or(SendError::TimeOverflow)?;
        Ok((start, end))
    }

    /// Puts a planned frame on the air if the duty-cycle limit allows it.
    pub(crate) fn commit(&mut self, start: SimInstant, end: SimInstant) -> Result<(), SendError> {
        if let Some(duty) = self.duty.as_mut() {
            duty.try_transmit(start, end)
                .map_err(SendError::DutyCycle)?;
        }
        let airtime = end.saturating_duration_since(start);
        if !airtime.is_zero() {
            // An instant frame overlaps nothing, so it need not be kept.
            self.pending.push_back((start, end));
        }
        self.tx_busy_until = end;
        self.stats.transmitted = self.stats.transmitted.saturating_add(1);
        self.stats.airtime = self.stats.airtime.saturating_add(airtime);
        Ok(())
    }

    /// Counts a refusal that was this radio's doing.
    pub(crate) fn count(&mut self, error: SendError) {
        let counter = match error {
            SendError::TxQueueFull => &mut self.stats.tx_queue_full,
            SendError::DutyCycle(_) => &mut self.stats.duty_cycle_refused,
            _ => return,
        };
        *counter = counter.saturating_add(1);
    }

    /// Whether a frame that survived the channel, on the air from `start` to
    /// `end`, reaches this radio. If not, it is counted as missed. A frame it
    /// hears keeps it from transmitting until `end`.
    pub(crate) fn try_receive(&mut self, start: SimInstant, end: SimInstant) -> bool {
        // Transmissions over by `now` can't overlap: `start` is never earlier.
        let deaf = self.pending.iter().any(|(s, e)| *s < end && start < *e);
        if deaf {
            let missed = &mut self.stats.missed_while_transmitting;
            *missed = missed.saturating_add(1);
        } else {
            self.rx_busy_until = self.rx_busy_until.max(end);
        }
        !deaf
    }
}

/// Refuses `requested` if it is earlier than `latest`.
pub(crate) fn check_time(latest: SimInstant, requested: SimInstant) -> Result<(), ClockError> {
    if requested < latest {
        return Err(ClockError::Backwards {
            now: latest,
            requested,
        });
    }
    Ok(())
}
