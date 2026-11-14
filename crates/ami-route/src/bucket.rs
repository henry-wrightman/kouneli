//! Token buckets in integer arithmetic, driven by the caller's time.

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

/// Thousandths of a token, so slow rates keep their fractions.
const MILLI: u64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TokenBucket {
    milli_tokens: u64,
    last: Millis,
}

impl TokenBucket {
    /// A full bucket, as of `now`.
    pub(crate) fn full(rate: &Rate, now: Millis) -> Self {
        Self {
            milli_tokens: u64::from(rate.burst).saturating_mul(MILLI),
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
        if !self.has(rate, now) {
            return false;
        }
        self.milli_tokens = self.milli_tokens.saturating_sub(MILLI);
        true
    }

    /// Adds the tokens earned since `last`. Time that hasn't yet earned a
    /// whole thousandth stays unspent, and time going backwards earns nothing.
    fn refill(&mut self, rate: &Rate, now: Millis) {
        let elapsed = now.0.saturating_sub(self.last.0);
        let per_period = u64::from(rate.count).saturating_mul(MILLI);
        let earned = elapsed
            .saturating_mul(per_period)
            .checked_div(rate.per.0)
            .unwrap_or(0);
        if earned == 0 {
            return;
        }
        let cap = u64::from(rate.burst).saturating_mul(MILLI);
        self.milli_tokens = self.milli_tokens.saturating_add(earned).min(cap);
        if self.milli_tokens == cap {
            // A full bucket banks no time.
            self.last = now;
            return;
        }
        let spent = earned
            .saturating_mul(rate.per.0)
            .checked_div(per_period)
            .unwrap_or(elapsed)
            .min(elapsed);
        self.last = Millis(self.last.0.saturating_add(spent));
    }
}
