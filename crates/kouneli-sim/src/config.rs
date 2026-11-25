//! Configuration limits and errors shared by the link and duty-cycle models.

use core::fmt;

/// Largest in-flight queue a [`Link`](crate::Link) may be configured with.
pub const MAX_LINK_CAPACITY: usize = 65_536;

/// Most transmissions a [`DutyCycleLimiter`](crate::DutyCycleLimiter) may
/// remember.
pub const MAX_DUTY_HISTORY: usize = kouneli_iface::radio::MAX_DUTY_HISTORY;

/// A configuration value outside its allowed range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// Queue capacity must be in `1..=max`.
    Capacity {
        /// The configured capacity.
        requested: usize,
        /// [`MAX_LINK_CAPACITY`].
        max: usize,
    },
    /// The frame limit is larger than the link can carry in one frame.
    FrameLimit {
        /// The configured limit in bytes.
        requested: usize,
        /// The most the link allows.
        max: usize,
    },
    /// Jitter must fit in `u64` nanoseconds.
    Jitter,
    /// A duty-cycle window must be longer than zero.
    Window,
    /// Duty-cycle history must be in `1..=max`.
    History {
        /// The configured history capacity.
        requested: usize,
        /// [`MAX_DUTY_HISTORY`].
        max: usize,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capacity { requested, max } => {
                write!(f, "queue capacity {requested} is not in 1..={max}")
            }
            Self::FrameLimit { requested, max } => {
                write!(f, "frame limit {requested} exceeds the link maximum {max}")
            }
            Self::Jitter => f.write_str("jitter does not fit in u64 nanoseconds"),
            Self::Window => f.write_str("duty-cycle window must be longer than zero"),
            Self::History { requested, max } => {
                write!(f, "duty-cycle history {requested} is not in 1..={max}")
            }
        }
    }
}

impl core::error::Error for ConfigError {}
