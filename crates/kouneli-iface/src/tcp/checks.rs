//! A TCP connection's budget for access codes that don't check (D134).
//! Checking a code costs a signature, and a connection carries one peer, so
//! a peer whose codes keep failing gets its frames dropped unchecked rather
//! than the node's time. Codes that check spend nothing, so a peer on the
//! network is never held back.

use std::time::Duration;

use tokio::time::Instant;

/// Codes that fail a connection may send at once before its frames go
/// unchecked; after that, one a second (*provisional*).
pub const FAILED_CODES_BURST: u32 = 4;

/// How often a connection may send one more code that fails.
const REFILL: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(super) struct Checks {
    left: u32,
    refilled: Instant,
}

impl Checks {
    pub(super) const fn new(now: Instant) -> Self {
        Self {
            left: FAILED_CODES_BURST,
            refilled: now,
        }
    }

    /// Whether a frame may be checked at `now`.
    pub(super) fn allow(&mut self, now: Instant) -> bool {
        // A full bucket earns nothing, so its next token is a period from now.
        if self.left >= FAILED_CODES_BURST {
            self.refilled = now;
            return true;
        }
        let elapsed = now.saturating_duration_since(self.refilled);
        let earned = elapsed
            .as_millis()
            .checked_div(REFILL.as_millis())
            .unwrap_or(0);
        let earned = u32::try_from(earned).unwrap_or(u32::MAX);
        if earned > 0 {
            self.left = self.left.saturating_add(earned).min(FAILED_CODES_BURST);
            self.refilled = REFILL
                .checked_mul(earned)
                .and_then(|span| self.refilled.checked_add(span))
                .filter(|_| self.left < FAILED_CODES_BURST)
                .unwrap_or(now);
        }
        self.left > 0
    }

    /// A frame's code was checked and failed.
    pub(super) fn failed(&mut self) {
        self.left = self.left.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{Checks, FAILED_CODES_BURST};

    #[test]
    fn a_burst_then_one_a_second_with_no_debt() {
        let start = Instant::now();
        let mut checks = Checks::new(start);
        for _ in 0..FAILED_CODES_BURST {
            assert!(checks.allow(start));
            checks.failed();
        }
        assert!(!checks.allow(start));
        let ms = |n| start + Duration::from_millis(n);
        assert!(!checks.allow(ms(999)));
        assert!(checks.allow(ms(1_000)));
        checks.failed();
        assert!(!checks.allow(ms(1_999)));
        // Failing while empty runs up no debt.
        checks.failed();
        assert!(checks.allow(ms(2_000)));
        // Idle long enough, it fills to the burst and no further.
        let mut later = Checks::new(start);
        later.failed();
        assert!(later.allow(ms(60_000)));
        for _ in 0..FAILED_CODES_BURST {
            assert!(later.allow(ms(60_000)));
            later.failed();
        }
        assert!(!later.allow(ms(60_000)));
        // Time going backwards earns nothing.
        assert!(!later.allow(start));
        // Full and quiet for most of a second, a burst then waits a whole one.
        let mut quiet = Checks::new(start);
        for _ in 0..FAILED_CODES_BURST {
            assert!(quiet.allow(ms(990)));
            quiet.failed();
        }
        assert!(!quiet.allow(ms(1_000)));
        assert!(quiet.allow(ms(1_990)));
    }
}
