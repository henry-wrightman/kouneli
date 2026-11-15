//! Token buckets in exact integer arithmetic, driven by the caller's time.

use crate::Millis;

/// `count` tokens every `per`, holding at most `burst`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    /// Tokens added each period.
    pub count: u32,
    /// The period.
    pub per: Millis,
    /// The most tokens held at once, and what a new bucket starts with.
    pub burst: u32,
}

impl Rate {
    /// Whether every field is above zero.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.count > 0 && self.per.0 > 0 && self.burst > 0
    }
}

/// Thousandths of a token.
const MILLI: u64 = 1_000;

/// A token bucket. It never hands out more than `burst` plus `count` per
/// `per` over any interval: the part of a period not yet worth a whole
/// thousandth of a token is carried exactly, not rounded away. Time must come
/// from a monotonic clock; time going backwards earns nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TokenBucket {
    milli_tokens: u64,
    /// Earned but not yet whole: in units of 1/`per` thousandths.
    remainder: u64,
    last: Millis,
}

impl TokenBucket {
    /// A full bucket, as of `now`.
    pub(crate) fn full(rate: &Rate, now: Millis) -> Self {
        Self {
            milli_tokens: cap(rate),
            remainder: 0,
            last: now,
        }
    }

    /// An empty bucket, as of `now`.
    pub(crate) const fn empty(now: Millis) -> Self {
        Self {
            milli_tokens: 0,
            remainder: 0,
            last: now,
        }
    }

    /// Whether a token is available at `now`, without taking it.
    pub(crate) fn has(&mut self, rate: &Rate, now: Millis) -> bool {
        self.refill(rate, now);
        self.milli_tokens >= MILLI
    }

    /// Takes a token if one is available at `now`.
    pub(crate) fn take(&mut self, rate: &Rate, now: Millis) -> bool {
        self.take_n(rate, now, 1)
    }

    /// Takes `n` tokens if that many are available at `now`.
    pub(crate) fn take_n(&mut self, rate: &Rate, now: Millis, n: u64) -> bool {
        self.refill(rate, now);
        let needed = n.saturating_mul(MILLI);
        if self.milli_tokens < needed {
            return false;
        }
        self.milli_tokens = self.milli_tokens.saturating_sub(needed);
        true
    }

    /// The earliest time at which `n` tokens are available, worked out from
    /// the bucket's state without changing it. `None` if `n` is more than the
    /// bucket holds.
    pub(crate) fn ready_at(&self, rate: &Rate, n: u64) -> Option<Millis> {
        let needed = n.saturating_mul(MILLI);
        if needed > cap(rate) {
            return None;
        }
        // A bucket that already holds enough is ready from its last refill.
        let Some(deficit) = needed.checked_sub(self.milli_tokens) else {
            return Some(self.last);
        };
        // After `e` ms the bucket has earned floor((e * count * MILLI +
        // remainder) / per), so it needs the smallest `e` with
        // e * count * MILLI >= deficit * per - remainder.
        let per_period = u128::from(rate.count).saturating_mul(u128::from(MILLI));
        let owed = u128::from(deficit)
            .saturating_mul(u128::from(rate.per.0))
            .saturating_sub(u128::from(self.remainder));
        let elapsed = u64::try_from(owed.div_ceil(per_period.max(1))).unwrap_or(u64::MAX);
        Some(self.last.saturating_add(Millis(elapsed)))
    }

    /// Whole tokens available at `now`.
    pub(crate) fn tokens(&mut self, rate: &Rate, now: Millis) -> u32 {
        self.refill(rate, now);
        u32::try_from(self.milli_tokens.checked_div(MILLI).unwrap_or(0)).unwrap_or(u32::MAX)
    }

    fn refill(&mut self, rate: &Rate, now: Millis) {
        // Zero elapsed time earns nothing below, so it needs no special case.
        let Some(elapsed) = now.0.checked_sub(self.last.0) else {
            return;
        };
        self.last = now;
        let per_period = u128::from(rate.count).saturating_mul(u128::from(MILLI));
        let total = u128::from(elapsed)
            .saturating_mul(per_period)
            .saturating_add(u128::from(self.remainder));
        let per = u128::from(rate.per.0);
        let earned = u64::try_from(total.checked_div(per).unwrap_or(0)).unwrap_or(u64::MAX);
        let remainder = u64::try_from(total.checked_rem(per).unwrap_or(0)).unwrap_or(0);
        let cap = cap(rate);
        self.milli_tokens = self.milli_tokens.saturating_add(earned).min(cap);
        // A full bucket carries nothing forward.
        self.remainder = if self.milli_tokens == cap {
            0
        } else {
            remainder
        };
    }
}

fn cap(rate: &Rate) -> u64 {
    u64::from(rate.burst).saturating_mul(MILLI)
}

#[cfg(test)]
mod tests {
    use super::{Rate, TokenBucket};
    use crate::Millis;

    const RATE: Rate = Rate {
        count: 10,
        per: Millis(1_000),
        burst: 20,
    };

    #[test]
    fn ready_at_refuses_more_than_the_bucket_holds() {
        let bucket = TokenBucket::empty(Millis(0));
        assert_eq!(bucket.ready_at(&RATE, 21), None);
        assert_eq!(bucket.ready_at(&RATE, 20), Some(Millis(2_000)));
        let full = TokenBucket::full(&RATE, Millis(5));
        assert_eq!(full.ready_at(&RATE, 20), Some(Millis(5)));
        assert_eq!(full.ready_at(&RATE, 21), None);
    }
}
