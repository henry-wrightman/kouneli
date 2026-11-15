//! The node's clock: milliseconds since the process first asked, so it only
//! goes forward.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ami_node::Millis;

static START: OnceLock<Instant> = OnceLock::new();

fn start() -> Instant {
    *START.get_or_init(Instant::now)
}

/// The time now.
pub(crate) fn now() -> Millis {
    Millis(u64::try_from(start().elapsed().as_millis()).unwrap_or(u64::MAX))
}

/// The instant `at` falls on, or a day from now if that is later or can't
/// be named.
pub(crate) fn instant(at: Millis) -> Instant {
    let now = Instant::now();
    let day = now.checked_add(Duration::from_secs(86_400)).unwrap_or(now);
    start()
        .checked_add(Duration::from_millis(at.0))
        .map_or(day, |instant| instant.min(day))
}
