//! What a transport node keeps for the path requests it passes on (spec §8,
//! decision register D46): which interfaces wait for an answer about each
//! destination, and how many requests each interface has had passed on this
//! minute. Both are bounded: waits last one request interval, at most 1,024
//! destinations wait at once and at most 8 interfaces on each, and the
//! budget holds one counter per open interface.

use std::collections::BTreeMap;

use ami_route::Millis;
use ami_types::limits::PENDING_PATH_REQUESTS_MAX;
use ami_types::{Destination, InterfaceId};

use crate::path_requests::PATH_REQUEST_INTERVAL;

/// Requests from one interface that a transport node passes on in a minute
/// (*provisional*).
pub const PATH_REQUESTS_PASSED_ON_PER_MINUTE: u32 = 30;

/// Interfaces that can wait on one destination at once.
const WAITING_INTERFACES_MAX: usize = 8;

const MINUTE_MS: u64 = 60_000;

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

#[derive(Debug, Default)]
pub(crate) struct PathWaits {
    waiting: BTreeMap<Destination, Wait>,
    /// Each interface's minute and the requests passed on in it.
    passed: BTreeMap<InterfaceId, (u64, u32)>,
}

impl PathWaits {
    /// Records that `interface` waits for an answer about `destination`.
    /// Returns false if there is no room: too many destinations wait, or
    /// too many interfaces wait on this one.
    pub(crate) fn wait_for(
        &mut self,
        destination: Destination,
        interface: InterfaceId,
        now: Millis,
    ) -> bool {
        if let Some(wait) = self
            .waiting
            .get_mut(&destination)
            .filter(|wait| wait.is_live(now))
        {
            if wait.interfaces.contains(&interface) {
                return true;
            }
            if wait.interfaces.len() >= WAITING_INTERFACES_MAX {
                return false;
            }
            wait.interfaces.push(interface);
            return true;
        }
        if self.waiting.len() >= PENDING_PATH_REQUESTS_MAX {
            self.waiting.retain(|_, wait| wait.is_live(now));
            if self.waiting.len() >= PENDING_PATH_REQUESTS_MAX {
                return false;
            }
        }
        let wait = Wait {
            since: now,
            interfaces: vec![interface],
        };
        self.waiting.insert(destination, wait);
        true
    }

    /// The interfaces still waiting at `now` for an answer about
    /// `destination`, which no longer wait.
    pub(crate) fn take(&mut self, destination: &Destination, now: Millis) -> Vec<InterfaceId> {
        self.waiting
            .remove(destination)
            .filter(|wait| wait.is_live(now))
            .map_or_else(Vec::new, |wait| wait.interfaces)
    }

    /// Spends one of `interface`'s requests passed on this minute, if any
    /// are left.
    pub(crate) fn spend(&mut self, interface: InterfaceId, now: Millis) -> bool {
        let minute = now.0 / MINUTE_MS;
        let (window, count) = self.passed.entry(interface).or_insert((minute, 0));
        if *window != minute {
            *window = minute;
            *count = 0;
        }
        if *count >= PATH_REQUESTS_PASSED_ON_PER_MINUTE {
            return false;
        }
        *count = count.saturating_add(1);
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
