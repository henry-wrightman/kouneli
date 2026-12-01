//! Relayed announces waiting to go out (spec §8, decision register D21): one
//! bounded first-in, first-out queue per open interface, sent within a byte
//! budget that is a share of the interface's bitrate.
//!
//! This is an announce budget, not a duty-cycle limiter: radio limits
//! (RADIO-1) are enforced per radio by `kouneli-iface`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use kouneli_types::limits::MTU;
use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::RANDOM_HASH_LEN;

use crate::bucket::TokenBucket;
use crate::{Millis, Rate, RouterConfig};

/// Budgets are counted in bytes per this period, so slow links keep their
/// fractions: at this period, a link's bytes equal its bits per second times
/// its share in parts per thousand.
const BUDGET_PERIOD: Millis = Millis(8_000_000);

/// How an interface reaches its neighbours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Medium {
    /// Many nodes hear every frame, as on LoRa or UDP broadcast. A relay also
    /// goes back out on the interface it arrived on, or multi-hop paths over
    /// one radio would never form.
    Shared,
    /// One peer per interface, such as a TCP connection. A relay never goes
    /// back where it came from.
    PointToPoint,
}

/// Which interfaces a relay goes to, besides never back where it came from
/// on a point-to-point interface (D135).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Onto {
    /// Every open interface.
    All,
    /// All but radios: a browser's announce.
    NotRadios,
    /// Radios only: what a browser's announce skipped, once a copy arrives
    /// from elsewhere.
    Radios,
}

#[derive(Debug)]
struct Queued {
    destination: Destination,
    /// The random hash of the announce queued, telling it from others for
    /// the same destination.
    random_hash: [u8; RANDOM_HASH_LEN],
    /// Whether it answers a path request rather than relays (D45).
    answer: bool,
    enqueued: Millis,
    bytes: Arc<[u8]>,
}

#[derive(Debug)]
struct Outbound {
    rate: Rate,
    budget: TokenBucket,
    medium: Medium,
    /// Whether it is a radio, which browsers' announces don't go to (D135).
    radio: bool,
    queue: VecDeque<Queued>,
}

#[derive(Debug)]
pub(crate) struct Relays {
    interfaces: BTreeMap<InterfaceId, Outbound>,
    share_ppm: u32,
    queue_max: usize,
    max_age: Millis,
    max_interfaces: usize,
}

impl Relays {
    pub(crate) fn new(config: &RouterConfig) -> Self {
        Self {
            interfaces: BTreeMap::new(),
            share_ppm: config.announce_share_ppm,
            queue_max: config.announce_queue_max,
            max_age: config.announce_relay_max_age,
            max_interfaces: config.admission.max_interfaces,
        }
    }

    /// Opens `id`, or updates its bitrate and medium if it is open. A new
    /// interface's budget starts empty and an open one keeps its budget, so
    /// reopening never grants a fresh burst.
    pub(crate) fn open(
        &mut self,
        id: InterfaceId,
        bitrate_bps: u64,
        medium: Medium,
        now: Millis,
    ) -> bool {
        let Some(rate) = self.rate_for(bitrate_bps) else {
            return false;
        };
        if let Some(outbound) = self.interfaces.get_mut(&id) {
            outbound.rate = rate;
            outbound.medium = medium;
            return true;
        }
        if self.interfaces.len() >= self.max_interfaces {
            return false;
        }
        let outbound = Outbound {
            rate,
            budget: TokenBucket::empty(now),
            medium,
            radio: false,
            queue: VecDeque::new(),
        };
        self.interfaces.insert(id, outbound);
        true
    }

    /// Marks open interface `id` as a radio; false if it isn't open.
    pub(crate) fn mark_radio(&mut self, id: InterfaceId) -> bool {
        self.interfaces
            .get_mut(&id)
            .map(|outbound| outbound.radio = true)
            .is_some()
    }

    pub(crate) fn is_radio(&self, id: InterfaceId) -> bool {
        self.interfaces
            .get(&id)
            .is_some_and(|outbound| outbound.radio)
    }

    pub(crate) fn remove(&mut self, id: InterfaceId) {
        self.interfaces.remove(&id);
    }

    /// Drops every queued relay. Interfaces keep their budgets, so relaying
    /// again never grants a fresh burst.
    pub(crate) fn clear(&mut self) {
        for outbound in self.interfaces.values_mut() {
            outbound.queue.clear();
        }
    }

    pub(crate) fn queued(&self, id: InterfaceId) -> usize {
        self.interfaces
            .get(&id)
            .map_or(0, |outbound| outbound.queue.len())
    }

    /// Queues a relay for `destination` on the open interfaces `onto` says,
    /// except the arrival interface when it is point-to-point. A queued
    /// relay for the same destination is replaced in place. A full queue
    /// keeps what it has: a newcomer, however few hops it claims, never
    /// pushes out a queued relay.
    pub(crate) fn enqueue(
        &mut self,
        (arrival, onto): (InterfaceId, Onto),
        (destination, random_hash): (Destination, [u8; RANDOM_HASH_LEN]),
        bytes: &Arc<[u8]>,
        now: Millis,
    ) {
        for (id, outbound) in &mut self.interfaces {
            if *id == arrival && outbound.medium == Medium::PointToPoint {
                continue;
            }
            let wanted = match onto {
                Onto::All => true,
                Onto::NotRadios => !outbound.radio,
                Onto::Radios => outbound.radio,
            };
            if !wanted {
                continue;
            }
            let existing = outbound
                .queue
                .iter_mut()
                .find(|q| q.destination == destination);
            if let Some(queued) = existing {
                queued.random_hash = random_hash;
                queued.answer = false;
                queued.bytes = Arc::clone(bytes);
                queued.enqueued = now;
            } else if outbound.queue.len() < self.queue_max {
                outbound.queue.push_back(Queued {
                    destination,
                    random_hash,
                    answer: false,
                    enqueued: now,
                    bytes: Arc::clone(bytes),
                });
            }
        }
    }

    /// Queues `bytes`, an answer to a path request for `destination`'s
    /// announce with `random_hash`, on `id` alone (D45). Something already
    /// queued there for that announce stays as it is: a relay answers the
    /// request too, and is still relayed on by those who hear it. One for
    /// an older announce is replaced. Requests cost nothing, so answers
    /// take at most a quarter of the queue, leaving the rest for relays.
    /// Returns whether an answer, or a relay that serves as one, is queued.
    pub(crate) fn enqueue_on(
        &mut self,
        id: InterfaceId,
        (destination, random_hash): (Destination, [u8; RANDOM_HASH_LEN]),
        bytes: &Arc<[u8]>,
        now: Millis,
    ) -> bool {
        let room = self.queue_max.checked_div(4).unwrap_or(0).max(1);
        let Some(outbound) = self.interfaces.get_mut(&id) else {
            return false;
        };
        let existing = outbound
            .queue
            .iter()
            .position(|q| q.destination == destination);
        let current = existing
            .and_then(|at| outbound.queue.get(at))
            .is_some_and(|q| q.random_hash == random_hash);
        if current {
            return true;
        }
        let answers = outbound.queue.iter().filter(|q| q.answer).count();
        if answers >= room || (existing.is_none() && outbound.queue.len() >= self.queue_max) {
            return false;
        }
        let queued = Queued {
            destination,
            random_hash,
            answer: true,
            enqueued: now,
            bytes: Arc::clone(bytes),
        };
        match existing.and_then(|at| outbound.queue.get_mut(at)) {
            Some(older) => *older = queued,
            None => outbound.queue.push_back(queued),
        }
        true
    }

    /// The oldest queued relay for `id` that hasn't gone stale, if the budget
    /// covers it at `now`. Stale relays are dropped: sent late, they would act
    /// as replays.
    pub(crate) fn next(&mut self, id: InterfaceId, now: Millis) -> Option<Vec<u8>> {
        let max_age = self.max_age;
        let outbound = self.interfaces.get_mut(&id)?;
        outbound
            .queue
            .retain(|queued| queued.enqueued.saturating_add(max_age) > now);
        let len = outbound.queue.front()?.bytes.len();
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        if !outbound.budget.take_n(&outbound.rate, now, len) {
            return None;
        }
        outbound
            .queue
            .pop_front()
            .map(|queued| queued.bytes.to_vec())
    }

    /// The earliest time after `after` at which an interface's budget covers
    /// its oldest queued relay, or that relay goes stale and is dropped,
    /// whichever comes first. A relay already covered by `after` isn't
    /// reported: it waits only for its interface to have room.
    pub(crate) fn next_due(&self, after: Millis) -> Option<Millis> {
        self.interfaces
            .values()
            .filter_map(|outbound| {
                let front = outbound.queue.front()?;
                let len = u64::try_from(front.bytes.len()).unwrap_or(u64::MAX);
                let stale = front.enqueued.saturating_add(self.max_age);
                let covered = outbound.budget.ready_at(&outbound.rate, len);
                Some(covered.map_or(stale, |covered| covered.min(stale)))
            })
            .filter(|due| *due > after)
            .min()
    }

    /// Drops every relay that has gone stale by `now`, on every interface,
    /// including those with no room to send.
    pub(crate) fn drop_stale(&mut self, now: Millis) {
        let max_age = self.max_age;
        for outbound in self.interfaces.values_mut() {
            outbound
                .queue
                .retain(|queued| queued.enqueued.saturating_add(max_age) > now);
        }
    }

    /// Whether an interface's oldest queued relay was already covered by its
    /// budget at `at`.
    pub(crate) fn any_covered(&self, at: Millis) -> bool {
        self.interfaces.values().any(|outbound| {
            outbound.queue.front().is_some_and(|front| {
                let len = u64::try_from(front.bytes.len()).unwrap_or(u64::MAX);
                outbound
                    .budget
                    .ready_at(&outbound.rate, len)
                    .is_some_and(|covered| covered <= at)
            })
        })
    }

    /// The byte budget for a link of `bitrate_bps`: its share, with room for
    /// at least one full packet or a second's worth, whichever is larger.
    /// `None` when the share comes to less than a byte per 8,000 seconds.
    fn rate_for(&self, bitrate_bps: u64) -> Option<Rate> {
        let per_period = bitrate_bps
            .saturating_mul(u64::from(self.share_ppm))
            .checked_div(1_000)?;
        if per_period == 0 {
            return None;
        }
        let count = u32::try_from(per_period).unwrap_or(u32::MAX);
        let per_second = count.checked_div(8_000).unwrap_or(0);
        let mtu = u32::try_from(MTU).unwrap_or(u32::MAX);
        Some(Rate {
            count,
            per: BUDGET_PERIOD,
            burst: per_second.max(mtu),
        })
    }
}
