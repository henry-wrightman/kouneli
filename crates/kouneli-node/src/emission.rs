//! Emission times for the node's own announces (spec §8, invariant ROUTE-2,
//! decision register D58): each is the later of the driver's clock and one
//! more than the last, so they strictly increase even when the clock is
//! behind or unset. A driver that stores times across restarts says so, and
//! from then on frames wait whenever a time past the one stored is used,
//! until the driver stores a later one. It stores [`EMISSION_RESERVE`]
//! ahead, so it writes about once a minute at most, however often the node
//! announces.

use kouneli_route::Millis;
use kouneli_wire::EMISSION_TIME_MAX;

/// How far ahead of the latest emission time used the driver stores one, in
/// seconds. A restart then resumes at most this far ahead of the clock.
pub const EMISSION_RESERVE: u64 = 60;

#[derive(Debug, Default)]
pub(crate) struct EmissionClock {
    /// Unix seconds less the node's own, once the driver has given a time.
    offset: Option<u64>,
    /// The last time used, or the one stored before the node started.
    last: u64,
    /// The last time the driver stored, if it keeps them.
    stored: Option<u64>,
}

impl EmissionClock {
    /// Unix time is `unix_secs` at `now`.
    pub(crate) fn set_unix_time(&mut self, now: Millis, unix_secs: u64) {
        self.offset = Some(unix_secs.saturating_sub(seconds(now)));
    }

    /// The driver stores times, and last stored `stored`.
    pub(crate) fn keep(&mut self, stored: u64) {
        self.last = self.last.max(stored);
        self.stored = Some(stored);
    }

    /// The time for an announce made at `now`, or `None` once times would
    /// pass what 5 bytes hold.
    pub(crate) fn next(&mut self, now: Millis) -> Option<u64> {
        let clock = self
            .offset
            .map_or(0, |offset| offset.saturating_add(seconds(now)));
        let time = clock.max(self.last.checked_add(1)?);
        if time > EMISSION_TIME_MAX {
            return None;
        }
        self.last = time;
        Some(time)
    }

    /// The time the driver must store before frames leave, if any.
    pub(crate) fn to_store(&self) -> Option<u64> {
        self.stored.filter(|&stored| stored < self.last).map(|_| {
            self.last
                .saturating_add(EMISSION_RESERVE)
                .min(EMISSION_TIME_MAX)
        })
    }

    /// The driver stored `time`.
    pub(crate) fn stored(&mut self, time: u64) {
        if let Some(stored) = &mut self.stored {
            *stored = (*stored).max(time);
        }
    }
}

fn seconds(now: Millis) -> u64 {
    now.0.checked_div(1_000).unwrap_or(0)
}
