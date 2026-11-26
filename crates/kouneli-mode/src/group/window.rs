//! A member's replay window for one sender's key (ADR 0016 decision 3): the
//! last [`WINDOW`] counters. A counter seen, or below the window, is refused,
//! so a recorded packet replayed after the duplicate cache moved on still is.

/// Counters a window remembers below the highest it has taken.
pub const WINDOW: u64 = 64;

/// The counters taken under one key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayWindow {
    /// The highest counter taken, if any.
    top: Option<u64>,
    /// Bit `n` is set when `top - n` was taken.
    seen: u64,
}

impl ReplayWindow {
    /// An empty window.
    #[must_use]
    pub const fn new() -> Self {
        Self { top: None, seen: 0 }
    }

    /// Takes `counter` if it is new and within the window: true if taken.
    pub fn take(&mut self, counter: u64) -> bool {
        let Some(top) = self.top else {
            self.top = Some(counter);
            self.seen = 1;
            return true;
        };
        if counter > top {
            let shift = counter.saturating_sub(top);
            self.seen = u32::try_from(shift)
                .ok()
                .and_then(|shift| self.seen.checked_shl(shift))
                .unwrap_or(0);
            // The newest counter's bit, which the shift left clear.
            self.seen |= 1;
            self.top = Some(counter);
            return true;
        }
        let age = top.saturating_sub(counter);
        let Some(bit) = u32::try_from(age)
            .ok()
            .and_then(|age| 1_u64.checked_shl(age))
        else {
            return false;
        };
        if self.seen & bit != 0 {
            return false;
        }
        self.seen |= bit;
        true
    }
}
