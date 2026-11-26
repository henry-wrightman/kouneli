//! The node's clock: milliseconds since the process first asked, so it only
//! goes forward.

use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use kouneli_node::Millis;

static START: OnceLock<Instant> = OnceLock::new();

fn start() -> Instant {
    *START.get_or_init(Instant::now)
}

/// The time now.
pub(crate) fn now() -> Millis {
    Millis(u64::try_from(start().elapsed().as_millis()).unwrap_or(u64::MAX))
}

/// The time `at` falls on, by the node's clock: before the clock started,
/// its start.
pub(crate) fn at(at: Instant) -> Millis {
    let since = at.saturating_duration_since(start());
    Millis(u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

/// Unix time in seconds, or `None` if the system clock is before 1970.
pub(crate) fn unix_now() -> Option<u64> {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|since| since.as_secs())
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use kouneli_node::Millis;

    use super::{instant, now};

    #[test]
    fn the_clock_goes_forward_and_maps_back_to_instants() {
        let first = now();
        std::thread::sleep(Duration::from_millis(5));
        let later = now();
        assert!(later.0 >= first.0 + 5);
        let back = instant(later);
        assert!(back <= Instant::now() && back + Duration::from_millis(50) >= Instant::now());
        assert!(instant(Millis(u64::MAX)) <= Instant::now() + Duration::from_secs(86_401));
    }
}
