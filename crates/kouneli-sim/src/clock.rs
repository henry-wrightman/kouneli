//! A virtual clock that moves only when the simulation advances it.

use core::fmt;
use core::time::Duration;

/// A point in simulated time, measured from the start of the simulation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SimInstant(Duration);

impl SimInstant {
    /// The start of the simulation.
    pub const ZERO: Self = Self(Duration::ZERO);

    /// The instant `elapsed` after the start of the simulation.
    #[must_use]
    pub const fn from_start(elapsed: Duration) -> Self {
        Self(elapsed)
    }

    /// Time elapsed since the start of the simulation.
    #[must_use]
    pub const fn since_start(self) -> Duration {
        self.0
    }

    /// `self + d`, or `None` on overflow.
    #[must_use]
    pub fn checked_add(self, d: Duration) -> Option<Self> {
        self.0.checked_add(d).map(Self)
    }

    /// `self - earlier`, or `None` if `earlier` is later than `self`.
    #[must_use]
    pub fn checked_duration_since(self, earlier: Self) -> Option<Duration> {
        self.0.checked_sub(earlier.0)
    }

    /// `self - earlier`, or zero if `earlier` is later than `self`.
    #[must_use]
    pub fn saturating_duration_since(self, earlier: Self) -> Duration {
        self.0.saturating_sub(earlier.0)
    }
}

/// Why the clock refused to move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    /// The requested time is before the current time.
    Backwards {
        /// The clock's current time.
        now: SimInstant,
        /// The time that was asked for.
        requested: SimInstant,
    },
    /// The new time does not fit in a [`Duration`].
    Overflow,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backwards { now, requested } => write!(
                f,
                "simulated clock cannot go back from {:?} to {:?}",
                now.0, requested.0
            ),
            Self::Overflow => f.write_str("simulated clock overflowed"),
        }
    }
}

impl core::error::Error for ClockError {}

/// Simulated time. It starts at [`SimInstant::ZERO`] and never reads the
/// wall clock.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SimClock {
    now: SimInstant,
}

impl SimClock {
    /// A clock at the start of the simulation.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            now: SimInstant::ZERO,
        }
    }

    /// The current simulated time.
    #[must_use]
    pub const fn now(&self) -> SimInstant {
        self.now
    }

    /// Moves the clock forward by `by` and returns the new time. On overflow
    /// the clock does not move.
    pub fn advance(&mut self, by: Duration) -> Result<SimInstant, ClockError> {
        self.now = self.now.checked_add(by).ok_or(ClockError::Overflow)?;
        Ok(self.now)
    }

    /// Moves the clock to `to`, which must not be earlier than now.
    pub fn advance_to(&mut self, to: SimInstant) -> Result<(), ClockError> {
        if to < self.now {
            return Err(ClockError::Backwards {
                now: self.now,
                requested: to,
            });
        }
        self.now = to;
        Ok(())
    }
}
