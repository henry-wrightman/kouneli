//! Duty-cycle and dwell-time limits (spec §7 radio limits, invariant RADIO-1).
//!
//! A limit is a share of airtime over a sliding window: EU 868 MHz 1% is
//! 10,000 ppm per hour, and the US rule of 400 ms per channel in 20 s is
//! 20,000 ppm per 20 s on one channel. Times are offsets from any fixed
//! start the caller picks, so the simulator's clock and a driver's monotonic
//! clock both fit.

use core::fmt;
use core::time::Duration;
use std::collections::VecDeque;

/// Most transmissions a [`DutyCycleLimiter`] may remember.
pub const MAX_DUTY_HISTORY: usize = 65_536;

/// Parts per million in the whole window.
const PPM_SCALE: u32 = 1_000_000;

/// A share of airtime over a sliding window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AirtimeLimit {
    /// Length of the sliding window.
    pub window: Duration,
    /// Largest share of any window that may be spent transmitting, in parts
    /// per million.
    pub max_share_ppm: u32,
}

impl AirtimeLimit {
    /// The airtime the limit allows in an hour, at most the hour itself.
    #[must_use]
    pub fn per_hour(&self) -> Duration {
        let hour = Duration::from_secs(3_600);
        let share = self.max_share_ppm.min(PPM_SCALE);
        hour.checked_mul(share)
            .and_then(|scaled| scaled.checked_div(PPM_SCALE))
            .unwrap_or(hour)
    }
}

/// Why a limiter couldn't be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitError {
    /// The window must be longer than zero.
    Window,
    /// The share is above 1,000,000 ppm.
    Share,
    /// The history must hold `1..=max` transmissions.
    History {
        /// The capacity asked for.
        requested: usize,
        /// [`MAX_DUTY_HISTORY`].
        max: usize,
    },
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Window => f.write_str("duty-cycle window must be longer than zero"),
            Self::Share => f.write_str("duty-cycle share is above 1,000,000 ppm"),
            Self::History { requested, max } => {
                write!(f, "duty-cycle history {requested} is not in 1..={max}")
            }
        }
    }
}

impl core::error::Error for LimitError {}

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
    window: Duration,
    capacity: usize,
    budget: Duration,
    /// Accepted transmissions as (start, end), oldest first, not overlapping.
    history: VecDeque<(Duration, Duration)>,
}

impl DutyCycleLimiter {
    /// A limiter with no transmissions yet, remembering at most
    /// `history_capacity` of them. When the history is full, further
    /// transmissions are refused rather than forgotten (fail closed).
    ///
    /// # Errors
    ///
    /// [`LimitError`] for an empty window, a share above the whole window or
    /// a history outside `1..=`[`MAX_DUTY_HISTORY`].
    pub fn new(limit: AirtimeLimit, history_capacity: usize) -> Result<Self, LimitError> {
        if limit.window.is_zero() {
            return Err(LimitError::Window);
        }
        if limit.max_share_ppm > PPM_SCALE {
            return Err(LimitError::Share);
        }
        if history_capacity == 0 || history_capacity > MAX_DUTY_HISTORY {
            return Err(LimitError::History {
                requested: history_capacity,
                max: MAX_DUTY_HISTORY,
            });
        }
        Ok(Self {
            window: limit.window,
            capacity: history_capacity,
            budget: share_of(limit.window, limit.max_share_ppm),
            history: VecDeque::with_capacity(history_capacity),
        })
    }

    /// Most airtime allowed in any one window.
    #[must_use]
    pub const fn budget(&self) -> Duration {
        self.budget
    }

    /// Records a transmission from `start` to `end` if it keeps within the
    /// limit; otherwise records nothing and says why.
    ///
    /// # Errors
    ///
    /// [`DutyCycleError`] says why it was refused.
    pub fn try_transmit(&mut self, start: Duration, end: Duration) -> Result<(), DutyCycleError> {
        let airtime = end
            .checked_sub(start)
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
        let window_start = end.saturating_sub(self.window);
        let in_window = self.history.iter().filter(|(_, e)| *e > window_start);
        let used = in_window
            .clone()
            .map(|(s, e)| e.saturating_sub((*s).max(window_start)))
            .fold(Duration::ZERO, Duration::saturating_add);
        if used.saturating_add(airtime) > self.budget {
            return Err(DutyCycleError::Exceeded);
        }
        if in_window.count() >= self.capacity {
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

/// `window * ppm / 1,000,000`, rounded down.
fn share_of(window: Duration, ppm: u32) -> Duration {
    let ns = window
        .as_nanos()
        .saturating_mul(u128::from(ppm))
        .checked_div(u128::from(PPM_SCALE))
        .unwrap_or(0);
    let secs = u64::try_from(ns.checked_div(1_000_000_000).unwrap_or(0)).unwrap_or(u64::MAX);
    let sub = u32::try_from(ns.checked_rem(1_000_000_000).unwrap_or(0)).unwrap_or(0);
    Duration::new(secs, sub)
}
