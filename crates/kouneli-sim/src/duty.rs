//! Duty-cycle and dwell-time limits (spec §7 radio limits, invariant RADIO-1),
//! on simulated time.
//!
//! The rule itself is `kouneli-iface`'s, which the RNode driver uses too
//! (decision register D53). This keeps the simulator's types: a share in
//! [`Ppm`] and times as [`SimInstant`]s.

use crate::clock::SimInstant;
use crate::config::ConfigError;
use crate::rng::Ppm;
use kouneli_iface::radio::{self, AirtimeLimit, LimitError};
use core::time::Duration;

pub use kouneli_iface::radio::DutyCycleError;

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

/// Tracks recent transmissions and refuses any that would break the limit.
#[derive(Clone, Debug)]
pub struct DutyCycleLimiter(radio::DutyCycleLimiter);

impl DutyCycleLimiter {
    /// A limiter with no transmissions yet.
    pub fn new(limit: DutyCycleLimit) -> Result<Self, ConfigError> {
        let airtime = AirtimeLimit {
            window: limit.window,
            max_share_ppm: limit.max_share.get(),
        };
        radio::DutyCycleLimiter::new(airtime, limit.history_capacity)
            .map(Self)
            .map_err(|error| match error {
                // A `Ppm` is never above the whole window.
                LimitError::Window | LimitError::Share => ConfigError::Window,
                LimitError::History { requested, max } => ConfigError::History { requested, max },
            })
    }

    /// Most airtime allowed in any one window.
    #[must_use]
    pub const fn budget(&self) -> Duration {
        self.0.budget()
    }

    /// Records a transmission from `start` to `end` if it keeps within the
    /// limit; otherwise records nothing and says why.
    pub fn try_transmit(
        &mut self,
        start: SimInstant,
        end: SimInstant,
    ) -> Result<(), DutyCycleError> {
        self.0.try_transmit(start.since_start(), end.since_start())
    }
}
