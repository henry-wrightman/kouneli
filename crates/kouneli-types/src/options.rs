//! What a send may ask for beyond its destination, class and payload (spec
//! §12, ADR 0012): for now, a hold.

use core::time::Duration;

use crate::limits::HOLD_MAX;

/// Options for `send_with`. With none set it is `send`. More may be added,
/// such as custody at store nodes (ADR 0012, stage 2), without a new method.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct SendOptions {
    hold: Duration,
}

impl SendOptions {
    /// No options: a plain send.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            hold: Duration::ZERO,
        }
    }

    /// Holds the message for up to `hold`, sending it again when its
    /// recipient appears, until it is delivered or the hold ends. A hold
    /// over [`HOLD_MAX`] is cut to it; zero is a plain send.
    #[must_use]
    pub fn hold(self, hold: Duration) -> Self {
        Self {
            hold: hold.min(HOLD_MAX),
        }
    }

    /// How long the message is held: zero for a plain send.
    #[must_use]
    pub const fn held_for(&self) -> Duration {
        self.hold
    }
}
