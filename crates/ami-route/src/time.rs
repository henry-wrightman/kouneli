//! Time as callers pass it in: milliseconds on a monotonic clock.

/// A point in time, in milliseconds on the caller's monotonic clock, or a
/// duration in milliseconds. Used for expiry and rate limits, which only bound
/// resources; never to decide whether something is authentic or trusted
/// (spec §2). Callers must pass a monotonic clock: time going backwards earns
/// no tokens, and a value far in the future holds budgets until real time
/// catches up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Millis(pub u64);

impl Millis {
    /// `self` plus `duration`, stopping at the largest value.
    #[must_use]
    pub const fn saturating_add(self, duration: Self) -> Self {
        Self(self.0.saturating_add(duration.0))
    }
}
