//! Transfers this node sends (decision register D137): waiting, per
//! destination, in the order sent, the first in progress on the link to
//! it. The receiver's limits are mirrored, so this node never holds more
//! than a receiver would take.

use std::collections::{BTreeMap, VecDeque};

use kouneli_link::LinkId;
use kouneli_transfer::{CHUNK_LEN, MIN_RATE_BYTES_PER_S, Outgoing, STALL_US};
use kouneli_types::limits::{
    TRANSFER_PAYLOAD_MAX, TRANSFER_PEER_BYTES_MAX, TRANSFER_TOTAL_BYTES_MAX,
    TRANSFERS_PER_PEER_MAX, TRANSFERS_SENDING_MAX,
};
use kouneli_types::{Destination, Priority, ReceiptResolver, SendError, SendReceipt, Urgency};

use crate::links::Answer;

/// A transfer waiting or in progress.
#[derive(Debug)]
pub(crate) struct Sending {
    pub(crate) id: u32,
    pub(crate) class: Priority,
    /// Whether low-bandwidth interfaces may carry it (spec §13).
    pub(crate) urgency: Urgency,
    /// Link messages it takes: its start and each chunk.
    pub(crate) frames: u32,
    outgoing: Outgoing,
    /// A frame the link's window refused, sent first next time.
    held: Option<Vec<u8>>,
    /// Whether a frame has gone to the link.
    pub(crate) started: bool,
    /// When its first frame went to the link, in microseconds.
    started_us: Option<u64>,
    /// The link it goes on, once bound.
    pub(crate) link: Option<LinkId>,
    /// When its last frame went to the link, in microseconds.
    pub(crate) finished_us: Option<u64>,
    bytes: usize,
    resolver: ReceiptResolver,
}

impl Sending {
    /// The next frame for the link at `now_us`: one held back first.
    pub(crate) fn next_frame(&mut self, now_us: u64) -> Option<Vec<u8>> {
        let frame = self.held.take().or_else(|| self.outgoing.next_frame())?;
        self.started = true;
        self.started_us.get_or_insert(now_us);
        Some(frame)
    }

    /// When it ends unconfirmed: `STALL_US` after its last frame with no
    /// answer, or, once started, when it has taken longer than a receiver
    /// allows (D26): `STALL_US` plus its size at the slowest rate.
    fn deadline_us(&self) -> Option<u64> {
        let size_us = u64::try_from(self.bytes)
            .unwrap_or(u64::MAX)
            .saturating_mul(1_000_000)
            / MIN_RATE_BYTES_PER_S;
        let finish_by = self
            .started_us
            .map(|at| at.saturating_add(STALL_US).saturating_add(size_us));
        let answer_by = self.finished_us.map(|at| at.saturating_add(STALL_US));
        finish_by.into_iter().chain(answer_by).min()
    }

    /// Holds `frame` back, as the link's window was full.
    pub(crate) fn hold(&mut self, frame: Vec<u8>) {
        self.held = Some(frame);
    }

    /// Whether every frame has gone to the link.
    pub(crate) const fn is_sent(&self) -> bool {
        self.held.is_none() && self.outgoing.is_done()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Transfers {
    by_destination: BTreeMap<Destination, VecDeque<Sending>>,
    count: usize,
    bytes: usize,
    next_id: u32,
}

impl Transfers {
    /// Takes a transfer of `body`, its class byte first, to `to`.
    ///
    /// # Errors
    ///
    /// [`SendError::QueueFull`] past 4 transfers to `to`, 32 in all or
    /// 32 MiB in all, or once this node has used every transfer ID, and
    /// [`SendError::PayloadTooLarge`] above the transfer limit.
    pub(crate) fn admit(
        &mut self,
        to: Destination,
        class: Priority,
        urgency: Urgency,
        body: Vec<u8>,
    ) -> Result<SendReceipt, SendError> {
        let full = SendError::QueueFull { class };
        let queue = self.by_destination.get(&to);
        let queued = queue.map_or(0, VecDeque::len);
        let theirs = queue.map_or(0, |queue| queue.iter().map(|s| s.bytes).sum::<usize>());
        let bytes = self.bytes.saturating_add(body.len());
        if queued >= TRANSFERS_PER_PEER_MAX
            || theirs.saturating_add(body.len()) > TRANSFER_PEER_BYTES_MAX
            || self.count >= TRANSFERS_SENDING_MAX
            || bytes > TRANSFER_TOTAL_BYTES_MAX
        {
            return Err(full);
        }
        // IDs increase on every link and are never reused (D26).
        let id = self.next_id;
        let next_id = id.checked_add(1).ok_or(full)?;
        let len = body.len();
        let outgoing = Outgoing::new(id, body).map_err(|_| SendError::PayloadTooLarge {
            max: TRANSFER_PAYLOAD_MAX,
        })?;
        let (receipt, resolver) = SendReceipt::tracked();
        let sending = Sending {
            id,
            class,
            urgency,
            frames: frames(len),
            outgoing,
            held: None,
            started: false,
            started_us: None,
            link: None,
            finished_us: None,
            bytes: len,
            resolver,
        };
        self.by_destination
            .entry(to)
            .or_default()
            .push_back(sending);
        self.next_id = next_id;
        self.count = self.count.saturating_add(1);
        self.bytes = bytes;
        Ok(receipt)
    }

    /// Destinations with a transfer waiting or in progress.
    pub(crate) fn destinations(&self) -> Vec<Destination> {
        self.by_destination.keys().copied().collect()
    }

    /// The transfer in progress to `to`, or the next to start.
    pub(crate) fn front(&mut self, to: &Destination) -> Option<&mut Sending> {
        self.by_destination.get_mut(to)?.front_mut()
    }

    /// Ends the transfer in progress to `to`: its receipt `Delivered` if
    /// `delivered`, else `Unconfirmed`.
    pub(crate) fn finish(&mut self, to: &Destination, delivered: bool) {
        let Some(queue) = self.by_destination.get_mut(to) else {
            return;
        };
        if let Some(sending) = queue.pop_front() {
            self.count = self.count.saturating_sub(1);
            self.bytes = self.bytes.saturating_sub(sending.bytes);
            if delivered {
                sending.resolver.delivered();
            }
        }
        if queue.is_empty() {
            self.by_destination.remove(to);
        }
    }

    /// Settles the transfer a responder answered on `link`, if it is the
    /// one in progress there, and says whether it was; anything else is
    /// ignored.
    pub(crate) fn answer(&mut self, link: LinkId, answer: Answer) -> bool {
        let (id, delivered) = match answer {
            Answer::Received(id) => (id, true),
            Answer::Refused(id) => (id, false),
        };
        let to = self.by_destination.iter().find_map(|(to, queue)| {
            let front = queue.front()?;
            (front.link == Some(link) && front.started && front.id == id).then_some(*to)
        });
        if let Some(to) = to {
            self.finish(&to, delivered);
        }
        to.is_some()
    }

    /// Ends every transfer in progress past its deadline. Returns the links
    /// left with none to follow, whose answer may never come, so the node
    /// goes back to the usual window there (ADR 0020).
    pub(crate) fn expire(&mut self, now_us: u64) -> Vec<LinkId> {
        let quiet: Vec<Destination> = self
            .by_destination
            .iter()
            .filter(|(_, queue)| {
                queue
                    .front()
                    .and_then(Sending::deadline_us)
                    .is_some_and(|at| now_us >= at)
            })
            .map(|(to, _)| *to)
            .collect();
        let mut ended = Vec::new();
        for to in quiet {
            let link = self.front(&to).and_then(|sending| sending.link);
            self.finish(&to, false);
            if !self.by_destination.contains_key(&to) {
                ended.extend(link);
            }
        }
        ended
    }

    /// When the next transfer in progress reaches its deadline.
    pub(crate) fn next_expiry_us(&self) -> Option<u64> {
        self.by_destination
            .values()
            .filter_map(|queue| queue.front()?.deadline_us())
            .min()
    }

    /// Transfers waiting or in progress.
    pub(crate) const fn len(&self) -> usize {
        self.count
    }

    /// Gives up on every transfer, as when the node stops.
    pub(crate) fn abandon(&mut self) {
        self.by_destination.clear();
        self.count = 0;
        self.bytes = 0;
    }
}

/// Link messages a transfer of `len` bytes takes: its start, then a chunk
/// for each `CHUNK_LEN` bytes.
fn frames(len: usize) -> u32 {
    u32::try_from(len.div_ceil(CHUNK_LEN))
        .unwrap_or(u32::MAX)
        .saturating_add(1)
}

#[cfg(test)]
mod tests {
    use kouneli_transfer::{CHUNK_LEN, MIN_RATE_BYTES_PER_S, STALL_US};
    use kouneli_types::limits::TRANSFER_PEER_BYTES_MAX;
    use kouneli_types::{Delivery, Destination, Priority, SendError, Urgency};

    use super::{Transfers, frames};

    const TO: Destination = Destination::from_bytes([1; 16]);

    #[test]
    fn a_transfer_takes_a_start_and_a_frame_per_chunk() {
        assert_eq!(frames(1), 2);
        assert_eq!(frames(CHUNK_LEN), 2);
        assert_eq!(frames(CHUNK_LEN + 1), 3);
        assert_eq!(frames(8_388_608), 20_765);
    }

    #[test]
    fn a_destination_holds_8_mib_at_most() {
        let mut transfers = Transfers::default();
        let class = Priority::Bulk;
        transfers
            .admit(
                TO,
                class,
                Urgency::Normal,
                vec![0; TRANSFER_PEER_BYTES_MAX - 1],
            )
            .unwrap();
        assert_eq!(
            transfers
                .admit(TO, class, Urgency::Normal, vec![0; 2])
                .err(),
            Some(SendError::QueueFull { class })
        );
        transfers
            .admit(TO, class, Urgency::Normal, vec![0; 1])
            .unwrap();
        let other = Destination::from_bytes([2; 16]);
        transfers
            .admit(other, class, Urgency::Normal, vec![0; 2])
            .unwrap();
    }

    #[test]
    fn the_node_holds_32_transfers_at_most() {
        let mut transfers = Transfers::default();
        let class = Priority::Sync;
        for i in 0..32u8 {
            let to = Destination::from_bytes([i / 4; 16]);
            transfers
                .admit(to, class, Urgency::Normal, vec![0; 1])
                .unwrap();
        }
        let to = Destination::from_bytes([200; 16]);
        assert_eq!(
            transfers
                .admit(to, class, Urgency::Normal, vec![0; 1])
                .err(),
            Some(SendError::QueueFull { class })
        );
    }

    #[test]
    fn the_node_holds_32_mib_at_most() {
        let mut transfers = Transfers::default();
        let class = Priority::Bulk;
        for i in 0..4u8 {
            let to = Destination::from_bytes([i; 16]);
            transfers
                .admit(to, class, Urgency::Normal, vec![0; TRANSFER_PEER_BYTES_MAX])
                .unwrap();
        }
        let to = Destination::from_bytes([9; 16]);
        assert_eq!(
            transfers
                .admit(to, class, Urgency::Normal, vec![0; 1])
                .err(),
            Some(SendError::QueueFull { class })
        );
        transfers.finish(&Destination::from_bytes([0; 16]), false);
        transfers
            .admit(to, class, Urgency::Normal, vec![0; TRANSFER_PEER_BYTES_MAX])
            .unwrap();
    }

    #[test]
    fn a_transfer_ends_once_it_takes_longer_than_the_receiver_allows() {
        let mut transfers = Transfers::default();
        let len = 51_200;
        let receipt = transfers
            .admit(TO, Priority::Bulk, Urgency::Normal, vec![0; len])
            .unwrap();
        // Waiting for its link costs it nothing.
        let _ = transfers.expire(STALL_US * 10);
        assert_eq!(receipt.delivery(), Delivery::Pending);
        let start = STALL_US * 10;
        transfers.front(&TO).unwrap().next_frame(start).unwrap();
        let allowed = STALL_US + u64::try_from(len).unwrap() * 1_000_000 / MIN_RATE_BYTES_PER_S;
        assert_eq!(transfers.next_expiry_us(), Some(start + allowed));
        let _ = transfers.expire(start + allowed - 1);
        assert_eq!(receipt.delivery(), Delivery::Pending);
        let _ = transfers.expire(start + allowed);
        assert_eq!(receipt.delivery(), Delivery::Unconfirmed);
        assert_eq!(transfers.len(), 0);
    }
}
