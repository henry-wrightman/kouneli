//! Time as callers pass it in: milliseconds on a monotonic clock.

/// A point in time, in milliseconds on the caller's monotonic clock, or a
/// duration in milliseconds. Only used for expiry, never for security
/// decisions (spec §2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Millis(pub u64);

impl Millis {
    /// `self` plus `duration`, stopping at the largest value.
    #[must_use]
    pub const fn saturating_add(self, duration: Self) -> Self {
        Self(self.0.saturating_add(duration.0))
    }
}
