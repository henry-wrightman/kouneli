//! Duty-cycle and dwell-time limits (spec §7 radio limits, invariant RADIO-1).
//!
//! A limit is a share of airtime over a sliding window: EU 868 MHz 1% is
//! 10,000 ppm per hour, and the US rule of 400 ms per channel in 20 s is
//! 20,000 ppm per 20 s on one channel.

use crate::clock::SimInstant;
use crate::config::{ConfigError, MAX_DUTY_HISTORY};
use crate::rng::Ppm;
use core::fmt;
use core::time::Duration;
use std::collections::VecDeque;

/// A duty-cycle limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DutyCycleLimit {
    /// Length of the sliding window.
    pub window: Duration,
    /// Largest share of any window that may be spent transmitting.
    pub max_share: Ppm,
    /// Most past transmissions remembered. When the history is full, further
    /// transmissions are refused rather than forgotten (fail closed).
    pub history_capacity: usize,
}

/// Why a transmission was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DutyCycleError {
    /// It would push some window over the limit.
    Exceeded,
    /// The history is full, so the limit could not be checked.
    HistoryFull,
    /// It ends before it starts, or overlaps an earlier transmission.
    InvalidInterval,
}

impl fmt::Display for DutyCycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Exceeded => "duty-cycle limit would be exceeded",
            Self::HistoryFull => "duty-cycle history is full",
            Self::InvalidInterval => "transmission interval is invalid",
        })
    }
}

impl core::error::Error for DutyCycleError {}

/// Tracks recent transmissions and refuses any that would break the limit.
///
/// The busiest window always ends where some transmission ends, and an
/// accepted transmission never changes windows ending earlier. So checking
/// only the window ending at each new transmission keeps every window within
/// the limit.
#[derive(Clone, Debug)]
pub struct DutyCycleLimiter {
    limit: DutyCycleLimit,
    budget: Duration,
    /// Accepted transmissions as (start, end), oldest first, not overlapping.
    history: VecDeque<(SimInstant, SimInstant)>,
}

impl DutyCycleLimiter {
    /// A limiter with no transmissions yet.
    pub fn new(limit: DutyCycleLimit) -> Result<Self, ConfigError> {
        if limit.window.is_zero() {
            return Err(ConfigError::Window);
        }
        let cap = limit.history_capacity;
        if cap == 0 || cap > MAX_DUTY_HISTORY {
            return Err(ConfigError::History {
                requested: cap,
                max: MAX_DUTY_HISTORY,
            });
        }
        let budget = share_of(limit.window, limit.max_share);
        Ok(Self {
            limit,
            budget,
            history: VecDeque::with_capacity(cap),
        })
    }

    /// Most airtime allowed in any one window.
    #[must_use]
    pub const fn budget(&self) -> Duration {
        self.budget
    }

    /// Records a transmission from `start` to `end` if it keeps within the
    /// limit; otherwise records nothing and says why.
    pub fn try_transmit(
        &mut self,
        start: SimInstant,
        end: SimInstant,
    ) -> Result<(), DutyCycleError> {
        let airtime = end
            .checked_duration_since(start)
            .ok_or(DutyCycleError::InvalidInterval)?;
        if self
            .history
            .back()
            .is_some_and(|(_, last_end)| start < *last_end)
        {
            return Err(DutyCycleError::InvalidInterval);
        }
        if airtime.is_zero() {
            return Ok(()); // Adds nothing to any window.
        }
        // Decide without changing the history: a refused transmission must
        // not prune entries that a later, earlier-ending one still overlaps.
        let window_start =
            SimInstant::from_start(end.since_start().saturating_sub(self.limit.window));
        let in_window = self.history.iter().filter(|(_, e)| *e > window_start);
        let used = in_window
            .clone()
            .map(|(s, e)| e.saturating_duration_since((*s).max(window_start)))
            .fold(Duration::ZERO, Duration::saturating_add);
        if used.saturating_add(airtime) > self.budget {
            return Err(DutyCycleError::Exceeded);
        }
        if in_window.count() >= self.limit.history_capacity {
            return Err(DutyCycleError::HistoryFull);
        }
        // Accepted, so no later window starts before this one: prune.
        while self
            .history
            .front()
            .is_some_and(|(_, e)| *e <= window_start)
        {
            self.history.pop_front();
        }
        self.history.push_back((start, end));
        Ok(())
    }
}

/// `window * share / 1,000,000`, rounded down.
fn share_of(window: Duration, share: Ppm) -> Duration {
    let ns = window
        .as_nanos()
        .saturating_mul(u128::from(share.get()))
        .checked_div(1_000_000)
        .unwrap_or(0);
    let secs = u64::try_from(ns.checked_div(1_000_000_000).unwrap_or(0)).unwrap_or(u64::MAX);
    let sub = u32::try_from(ns.checked_rem(1_000_000_000).unwrap_or(0)).unwrap_or(0);
    Duration::new(secs, sub)
}
