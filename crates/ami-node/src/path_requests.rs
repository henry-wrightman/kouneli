//! The path requests a node has sent and answered lately (spec §8,
//! decision register D44, D45). Each destination is asked for at most once
//! an interval, and each destination answered for at most once a longer
//! interval on each interface. Answers for the node's own destinations and,
//! on a transport node, for others are counted apart, so requests about
//! others can't use up the room its own answers need. Every table is
//! bounded: entries older than their interval make room, and while every
//! entry is younger the table refuses new ones.

use std::collections::BTreeMap;

use ami_route::Millis;
use ami_types::limits::PENDING_PATH_REQUESTS_MAX;
use ami_types::{Destination, InterfaceId};

/// How long a node waits before asking for a path to the same destination
/// again (*provisional*).
pub const PATH_REQUEST_INTERVAL: Millis = Millis(15_000);

/// How long a node waits before answering for one of its destinations
/// again on the same interface (*provisional*). Longer than the request
/// interval, so anyone asking can make an interface carry at most one
/// announce a minute for each destination.
pub const PATH_ANSWER_INTERVAL: Millis = Millis(60_000);

/// When each key was last used, for at most [`PENDING_PATH_REQUESTS_MAX`]
/// keys.
#[derive(Debug)]
struct Recent<K> {
    at: BTreeMap<K, Millis>,
    interval: Millis,
}

impl<K: Ord> Recent<K> {
    const fn new(interval: Millis) -> Self {
        Self {
            at: BTreeMap::new(),
            interval,
        }
    }

    /// Records `key` as used at `now`, unless it was used within the
    /// interval or there is no room. Time running backwards counts as within
    /// the interval.
    fn mark(&mut self, key: K, now: Millis) -> bool {
        let interval = self.interval;
        let recent = |at: &Millis| now < at.saturating_add(interval);
        if self.at.get(&key).is_some_and(recent) {
            return false;
        }
        if self.at.len() >= PENDING_PATH_REQUESTS_MAX {
            self.at.retain(|_, at| recent(at));
            if self.at.len() >= PENDING_PATH_REQUESTS_MAX {
                return false;
            }
        }
        self.at.insert(key, now);
        true
    }
}

#[derive(Debug)]
pub(crate) struct PathRequests {
    asked: Recent<Destination>,
    answered: Recent<(Destination, InterfaceId)>,
    relayed: Recent<(Destination, InterfaceId)>,
}

impl PathRequests {
    pub(crate) const fn new() -> Self {
        Self {
            asked: Recent::new(PATH_REQUEST_INTERVAL),
            answered: Recent::new(PATH_ANSWER_INTERVAL),
            relayed: Recent::new(PATH_ANSWER_INTERVAL),
        }
    }

    /// Whether it is time to ask for a path to `to` at `now`; if so, it is
    /// recorded.
    pub(crate) fn ask(&mut self, to: Destination, now: Millis) -> bool {
        self.asked.mark(to, now)
    }

    /// Whether to answer a request for `destination` on `interface` at
    /// `now`; if so, it is recorded.
    pub(crate) fn answer(
        &mut self,
        destination: Destination,
        interface: InterfaceId,
        now: Millis,
    ) -> bool {
        self.answered.mark((destination, interface), now)
    }

    /// Whether a transport node is to answer a request for `destination`,
    /// another node's, on `interface` at `now`; if so, it is recorded.
    pub(crate) fn answer_for_other(
        &mut self,
        destination: Destination,
        interface: InterfaceId,
        now: Millis,
    ) -> bool {
        self.relayed.mark((destination, interface), now)
    }
}
