//! Relayed announces waiting to go out (spec §8): one bounded queue per open
//! interface, sent fewest hops first, within a byte budget that is a share of
//! the interface's bitrate.

use std::collections::BTreeMap;

use ami_types::InterfaceId;
use ami_types::limits::MTU;

use crate::bucket::TokenBucket;
use crate::{Millis, Rate, RouterConfig};

/// Budgets are counted in bytes per this period, so slow links keep their
/// fractions: at this period, a link's bytes equal its bits per second times
/// its share in parts per thousand.
const BUDGET_PERIOD: Millis = Millis(8_000_000);

#[derive(Debug)]
struct Outbound {
    rate: Rate,
    budget: TokenBucket,
    /// Keyed by hops then arrival order: the first is sent next, the last is
    /// dropped when the queue is full.
    queue: BTreeMap<(u8, u64), Vec<u8>>,
}

#[derive(Debug)]
pub(crate) struct Relays {
    interfaces: BTreeMap<InterfaceId, Outbound>,
    next_seq: u64,
    share_ppm: u32,
    queue_max: usize,
    max_interfaces: usize,
}

impl Relays {
    pub(crate) fn new(config: &RouterConfig) -> Self {
        Self {
            interfaces: BTreeMap::new(),
            next_seq: 0,
            share_ppm: config.announce_share_ppm,
            queue_max: config.announce_queue_max,
            max_interfaces: config.admission.max_interfaces,
        }
    }

    pub(crate) fn open(&mut self, id: InterfaceId, bitrate_bps: u64, now: Millis) -> bool {
        let Some(rate) = self.rate_for(bitrate_bps) else {
            return false;
        };
        if let Some(outbound) = self.interfaces.get_mut(&id) {
            outbound.rate = rate;
            return true;
        }
        if self.interfaces.len() >= self.max_interfaces {
            return false;
        }
        let outbound = Outbound {
            rate,
            budget: TokenBucket::full(&rate, now),
            queue: BTreeMap::new(),
        };
        self.interfaces.insert(id, outbound);
        true
    }

    pub(crate) fn remove(&mut self, id: InterfaceId) {
        self.interfaces.remove(&id);
    }

    pub(crate) fn queued(&self, id: InterfaceId) -> usize {
        self.interfaces
            .get(&id)
            .map_or(0, |outbound| outbound.queue.len())
    }

    /// Queues `bytes` on every open interface except `arrival`. A full queue
    /// keeps its fewest-hop announces.
    pub(crate) fn enqueue_except(&mut self, arrival: InterfaceId, hops: u8, bytes: &[u8]) {
        let key = (hops, self.next_seq);
        self.next_seq = self.next_seq.saturating_add(1);
        for (id, outbound) in &mut self.interfaces {
            if *id == arrival {
                continue;
            }
            if outbound.queue.len() >= self.queue_max {
                match outbound.queue.last_key_value() {
                    Some((last, _)) if *last > key => {
                        outbound.queue.pop_last();
                    }
                    _ => continue,
                }
            }
            outbound.queue.insert(key, bytes.to_vec());
        }
    }

    /// The next queued announce for `id`, if its budget covers it at `now`.
    pub(crate) fn next(&mut self, id: InterfaceId, now: Millis) -> Option<Vec<u8>> {
        let outbound = self.interfaces.get_mut(&id)?;
        let len = outbound.queue.first_key_value()?.1.len();
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        if !outbound.budget.take_n(&outbound.rate, now, len) {
            return None;
        }
        outbound.queue.pop_first().map(|(_, bytes)| bytes)
    }

    /// The byte budget for a link of `bitrate_bps`: its share, with room for
    /// at least one full packet or a second's worth, whichever is larger.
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
