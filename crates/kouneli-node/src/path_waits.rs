//! What a transport node keeps for the path requests it passes on (spec §8,
//! decision register D46): which interfaces wait for an answer about each
//! destination, which requests it has seen, so copies that come back round
//! a loop are dropped, and how many it has passed on this minute, from each
//! interface and in all. Everything is bounded: a wait is created only for
//! a request passed on within budget, waits last one request interval, at
//! most 1,024 destinations wait and 1,024 requests are remembered, at most 8
//! interfaces wait on one destination, and the budget holds one counter per
//! open interface.

use std::collections::BTreeMap;

use kouneli_route::Millis;
use kouneli_types::limits::PENDING_PATH_REQUESTS_MAX;
use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::PATH_REQUEST_TAG_MAX;

use crate::path_requests::PATH_REQUEST_INTERVAL;

/// Requests from one interface that a transport node passes on in a minute
/// (*provisional*).
pub const PATH_REQUESTS_PASSED_ON_PER_MINUTE: u32 = 30;

/// Requests a transport node passes on in a minute in all (*provisional*),
/// so new connections, each with a fresh interface budget, can't add up.
pub const PATH_REQUESTS_PASSED_ON_IN_ALL_PER_MINUTE: u32 = 120;

/// Interfaces that can wait on one destination at once.
const WAITING_INTERFACES_MAX: usize = 8;

/// How long a request passed on is remembered, so a copy that comes back
/// round a loop, however slowly, is dropped.
const SEEN_FOR: Millis = Millis(4 * PATH_REQUEST_INTERVAL.0);

const MINUTE_MS: u64 = 60_000;

/// A request's tag, with its length first, as a fixed-size key.
type Tag = [u8; PATH_REQUEST_TAG_MAX + 1];

fn tag_key(tag: &[u8]) -> Tag {
    let mut key = [0; PATH_REQUEST_TAG_MAX + 1];
    let len = u8::try_from(tag.len()).unwrap_or(u8::MAX);
    for (to, from) in key.iter_mut().zip(core::iter::once(&len).chain(tag)) {
        *to = *from;
    }
    key
}

#[derive(Debug)]
struct Wait {
    since: Millis,
    interfaces: Vec<InterfaceId>,
}

impl Wait {
    fn is_live(&self, now: Millis) -> bool {
        now < self.since.saturating_add(PATH_REQUEST_INTERVAL)
    }
}

/// A count for the current minute. Time running backwards keeps counting.
#[derive(Debug, Default, Clone, Copy)]
struct Window {
    minute: u64,
    count: u32,
}

impl Window {
    fn has_room(&mut self, limit: u32, now: Millis) -> bool {
        let minute = now.0 / MINUTE_MS;
        if minute > self.minute {
            *self = Self { minute, count: 0 };
        }
        self.count < limit
    }
}

#[derive(Debug, Default)]
pub(crate) struct PathWaits {
    waiting: BTreeMap<Destination, Wait>,
    seen: BTreeMap<(Destination, Tag), Millis>,
    passed: BTreeMap<InterfaceId, Window>,
    in_all: Window,
}

impl PathWaits {
    /// Whether the request for `destination` with `tag` was seen within
    /// the last minute: a copy that came back round a loop.
    pub(crate) fn seen(&self, destination: Destination, tag: &[u8], now: Millis) -> bool {
        self.seen
            .get(&(destination, tag_key(tag)))
            .is_some_and(|at| now < at.saturating_add(SEEN_FOR))
    }

    /// Remembers the request for `destination` with `tag`, forgetting the
    /// oldest when full.
    pub(crate) fn remember(&mut self, destination: Destination, tag: &[u8], now: Millis) {
        if self.seen.len() >= PENDING_PATH_REQUESTS_MAX {
            self.seen.retain(|_, at| now < at.saturating_add(SEEN_FOR));
        }
        if self.seen.len() >= PENDING_PATH_REQUESTS_MAX
            && let Some(oldest) = self.seen.iter().min_by_key(|(_, at)| **at).map(|(k, _)| *k)
        {
            self.seen.remove(&oldest);
        }
        self.seen.insert((destination, tag_key(tag)), now);
    }

    /// Adds `interface` to a live wait for `destination`, if there is one.
    /// Returns whether there is: then the request needs passing on no
    /// further. A wait already holding its most interfaces takes no more.
    pub(crate) fn join(
        &mut self,
        destination: Destination,
        interface: InterfaceId,
        now: Millis,
    ) -> bool {
        let Some(wait) = self
            .waiting
            .get_mut(&destination)
            .filter(|wait| wait.is_live(now))
        else {
            return false;
        };
        if !wait.interfaces.contains(&interface) && wait.interfaces.len() < WAITING_INTERFACES_MAX {
            wait.interfaces.push(interface);
        }
        true
    }

    /// Starts a wait by `interface` for `destination`, for a request just
    /// passed on. With every destination's wait still live, there is no
    /// room and nothing is recorded.
    pub(crate) fn start(&mut self, destination: Destination, interface: InterfaceId, now: Millis) {
        if self.waiting.len() >= PENDING_PATH_REQUESTS_MAX {
            self.waiting.retain(|_, wait| wait.is_live(now));
            if self.waiting.len() >= PENDING_PATH_REQUESTS_MAX {
                return;
            }
        }
        let wait = Wait {
            since: now,
            interfaces: vec![interface],
        };
        self.waiting.insert(destination, wait);
    }

    /// The interfaces still waiting at `now` for an answer about
    /// `destination`, which no longer wait.
    pub(crate) fn take(&mut self, destination: &Destination, now: Millis) -> Vec<InterfaceId> {
        self.waiting
            .remove(destination)
            .filter(|wait| wait.is_live(now))
            .map_or_else(Vec::new, |wait| wait.interfaces)
    }

    /// Spends one request passed on from `interface` this minute, if both
    /// its budget and the node's have room.
    pub(crate) fn spend(&mut self, interface: InterfaceId, now: Millis) -> bool {
        let window = self.passed.entry(interface).or_default();
        if !window.has_room(PATH_REQUESTS_PASSED_ON_PER_MINUTE, now)
            || !self
                .in_all
                .has_room(PATH_REQUESTS_PASSED_ON_IN_ALL_PER_MINUTE, now)
        {
            return false;
        }
        window.count = window.count.saturating_add(1);
        self.in_all.count = self.in_all.count.saturating_add(1);
        true
    }

    /// Forgets `interface`, which has closed: its budget, and its waits.
    pub(crate) fn forget(&mut self, interface: InterfaceId) {
        self.passed.remove(&interface);
        for wait in self.waiting.values_mut() {
            wait.interfaces.retain(|waiting| *waiting != interface);
        }
        self.waiting.retain(|_, wait| !wait.interfaces.is_empty());
    }

    /// Destinations with interfaces waiting.
    pub(crate) fn len(&self) -> usize {
        self.waiting.len()
    }
}

#[cfg(test)]
mod tests {
    use kouneli_route::Millis;
    use kouneli_types::limits::PENDING_PATH_REQUESTS_MAX;
    use kouneli_types::{Destination, InterfaceId};

    use super::{PATH_REQUESTS_PASSED_ON_PER_MINUTE, PathWaits, SEEN_FOR, WAITING_INTERFACES_MAX};
    use crate::path_requests::PATH_REQUEST_INTERVAL;

    const TAG: &[u8] = &[1; 16];
    const ON: InterfaceId = InterfaceId::new(1);

    fn destination(n: usize) -> Destination {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&n.to_le_bytes());
        Destination::from_bytes(bytes)
    }

    #[test]
    fn a_request_is_remembered_for_a_minute() {
        assert_eq!(SEEN_FOR, Millis(60_000));
        let mut waits = PathWaits::default();
        waits.remember(destination(1), TAG, Millis(0));
        let last = Millis(SEEN_FOR.0.checked_sub(1).unwrap());
        assert!(waits.seen(destination(1), TAG, last));
        assert!(!waits.seen(destination(1), TAG, SEEN_FOR));
        assert!(
            !waits.seen(destination(1), &TAG[..15], Millis(0)),
            "another tag"
        );
    }

    #[test]
    fn a_full_memory_forgets_stale_requests_then_the_oldest() {
        let mut waits = PathWaits::default();
        for n in 0..PENDING_PATH_REQUESTS_MAX {
            waits.remember(destination(n), TAG, Millis(u64::try_from(n).unwrap()));
        }
        let fresh = Millis(SEEN_FOR.0.checked_sub(1).unwrap());
        waits.remember(destination(PENDING_PATH_REQUESTS_MAX), TAG, fresh);
        assert!(!waits.seen(destination(0), TAG, fresh), "the oldest goes");
        assert!(waits.seen(destination(1), TAG, fresh));
        assert!(waits.seen(destination(PENDING_PATH_REQUESTS_MAX), TAG, fresh));
        // Once they are stale, they make room together: a minute after the
        // last of the first ones, only the fresh one is left.
        let later = Millis(SEEN_FOR.0.checked_add(1_023).unwrap());
        waits.remember(destination(0), TAG, later);
        assert_eq!(waits.seen.len(), 2);
    }

    #[test]
    fn a_wait_takes_each_interface_once_and_at_most_eight() {
        let mut waits = PathWaits::default();
        assert!(!waits.join(destination(1), ON, Millis(0)), "no wait yet");
        waits.start(destination(1), ON, Millis(0));
        assert!(waits.join(destination(1), ON, Millis(0)));
        for id in 2..20 {
            assert!(waits.join(destination(1), InterfaceId::new(id), Millis(0)));
        }
        let waiting = waits.take(&destination(1), Millis(0));
        assert_eq!(waiting.len(), WAITING_INTERFACES_MAX);
        assert_eq!(waiting[0], ON);
        waits.start(destination(2), ON, Millis(0));
        assert!(waits.join(destination(2), ON, Millis(0)));
        assert_eq!(waits.take(&destination(2), Millis(0)), [ON]);
    }

    #[test]
    fn a_wait_ends_after_the_interval() {
        let mut waits = PathWaits::default();
        waits.start(destination(1), ON, Millis(0));
        assert!(!waits.join(destination(1), ON, PATH_REQUEST_INTERVAL));
        assert!(
            waits
                .take(&destination(1), PATH_REQUEST_INTERVAL)
                .is_empty()
        );
    }

    #[test]
    fn res_1_waits_stay_within_their_limit() {
        let mut waits = PathWaits::default();
        for n in 0..=PENDING_PATH_REQUESTS_MAX {
            waits.start(destination(n), ON, Millis(0));
        }
        assert_eq!(waits.len(), PENDING_PATH_REQUESTS_MAX);
        assert!(
            waits
                .take(&destination(PENDING_PATH_REQUESTS_MAX), Millis(0))
                .is_empty()
        );
        waits.start(destination(0), ON, PATH_REQUEST_INTERVAL);
        assert_eq!(waits.len(), 1, "stale waits make room");
    }

    #[test]
    fn the_budget_is_per_minute_whenever_in_the_minute() {
        let mut waits = PathWaits::default();
        for n in 0..PATH_REQUESTS_PASSED_ON_PER_MINUTE {
            assert!(waits.spend(ON, Millis(u64::from(n).checked_mul(1_000).unwrap())));
        }
        assert!(!waits.spend(ON, Millis(59_999)));
        assert!(waits.spend(ON, Millis(60_000)));
        assert!(
            waits.spend(InterfaceId::new(2), Millis(60_000)),
            "its own budget"
        );
    }
}
