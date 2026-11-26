//! A member's airtime for group proofs on one interface (ADR 0016 decision
//! 5): at most its budget an hour, across every sender. A proof past it is
//! dropped unanswered, and the sender's fallback copy follows. This caps
//! what a member holding a sender's key can make the others spend by
//! forging packets under it.

use core::time::Duration;

const HOUR_MS: u128 = 3_600_000;

/// Airtime for group proofs: a bucket that holds an hour's budget and fills
/// at that rate. Its level is kept in microseconds times milliseconds of an
/// hour, so refills taken in small steps lose nothing to rounding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofBudget {
    /// The budget an hour, or `None` for no limit.
    budget_us: Option<u128>,
    level: u128,
    at_ms: u64,
}

impl ProofBudget {
    /// A full bucket of `budget` an hour at `now`, or no limit at all, as
    /// [`AirTiming::proof_budget`](crate::AirTiming::proof_budget) gives.
    #[must_use]
    pub fn new(budget: Option<Duration>, now: u64) -> Self {
        let budget_us = budget.map(|budget| budget.as_micros());
        Self {
            budget_us,
            level: budget_us.map_or(0, |us| us.saturating_mul(HOUR_MS)),
            at_ms: now,
        }
    }

    /// Spends `airtime` at `now` if the bucket holds it: true if spent.
    pub fn spend(&mut self, now: u64, airtime: Duration) -> bool {
        let Some(budget_us) = self.budget_us else {
            return true;
        };
        let elapsed = u128::from(now.saturating_sub(self.at_ms));
        let full = budget_us.saturating_mul(HOUR_MS);
        let refill = budget_us.saturating_mul(elapsed);
        self.level = self.level.saturating_add(refill).min(full);
        self.at_ms = self.at_ms.max(now);
        let cost = airtime.as_micros().saturating_mul(HOUR_MS);
        if cost > self.level {
            return false;
        }
        self.level = self.level.saturating_sub(cost);
        true
    }
}
