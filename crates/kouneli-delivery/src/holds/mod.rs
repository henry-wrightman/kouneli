//! Messages the node holds for a recipient (spec §12, §13, ADR 0012,
//! decision register D77): the payload, not a packet, so each attempt is
//! encrypted afresh, and one receipt that any attempt's proof or link
//! acknowledgement settles. An attempt is made when the engine says the
//! recipient appeared, at most [`RELEASED_MAX`] of a destination's messages
//! at a time, oldest first, each spaced from its last attempt by the proof
//! wait, doubling to [`ATTEMPT_SPACING_MAX`], [`ATTEMPTS_MAX`] in all. The
//! receipt is unconfirmed when the hold ends or after the last attempt's
//! spacing. Bounded: [`HELD_PER_DESTINATION_MAX`] for each destination and
//! [`HELD_MAX`] in all, each at most [`HELD_PAYLOAD_MAX`] bytes.

use std::collections::BTreeMap;

use kouneli_crypto::SHA256_LEN;
use kouneli_route::Millis;
use kouneli_types::limits::ENCRYPTED_MDU;
use kouneli_types::{Delivery, Destination, Priority, ReceiptResolver, SendError, SendReceipt};
use kouneli_wire::IdentityPublic;

use crate::receipts::{PROOF_WAIT, proof_destination};

mod proofs;

/// Messages held for one destination at once (spec §13).
pub const HELD_PER_DESTINATION_MAX: usize = 32;

/// Messages held at once, for every destination (spec §13).
pub const HELD_MAX: usize = 512;

/// The largest payload held: a single packet's, less the class byte.
pub const HELD_PAYLOAD_MAX: usize = ENCRYPTED_MDU - 1;

/// Attempts at one message, at most (spec §12).
pub const ATTEMPTS_MAX: u8 = 16;

/// The longest spacing between two attempts at one message (ADR 0012).
pub const ATTEMPT_SPACING_MAX: Millis = Millis(60 * 60 * 1_000);

/// How often the node asks for a path to a destination it holds messages
/// for, at most (ADR 0012).
pub const PATH_ASK_INTERVAL: Millis = Millis(5 * 60 * 1_000);

/// A destination's messages released by one appearance, at most (ADR 0012).
pub const RELEASED_MAX: usize = 4;

/// One held message: its destination, and its place among those held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HeldId(Destination, u64);

impl HeldId {
    /// Where the message is held for.
    #[must_use]
    pub const fn destination(&self) -> Destination {
        self.0
    }
}

#[derive(Debug)]
struct Held {
    class: Priority,
    payload: Vec<u8>,
    /// When the hold ends.
    until: Millis,
    attempts: u8,
    /// When the next attempt may be made.
    next: Millis,
    /// Each single packet's hash, at most one per attempt.
    hashes: Vec<[u8; SHA256_LEN]>,
    signer: Option<IdentityPublic>,
    /// The latest attempt on a link, while the link may still settle it.
    link: Option<SendReceipt>,
    resolver: ReceiptResolver,
}

impl Held {
    fn link_pending(&self) -> bool {
        self.link
            .as_ref()
            .is_some_and(|receipt| receipt.delivery() == Delivery::Pending)
    }
}

/// The messages held, by destination and age.
/// What the table watches for one destination.
#[derive(Debug)]
struct Watch {
    /// When to ask next for its path.
    ask: Millis,
    /// The newest emission time of its announces heard while held for.
    heard: u64,
}

#[derive(Debug)]
pub struct Holds {
    held: BTreeMap<HeldId, Held>,
    /// Where each attempt's proof is addressed, and its message.
    proofs: BTreeMap<Destination, HeldId>,
    /// Each destination held for: when to ask next for its path, and the
    /// newest emission time heard from it.
    watched: BTreeMap<Destination, Watch>,
    /// The node has closed: nothing more is held.
    closed: bool,
    next_id: u64,
    spacing: Millis,
    /// Hashes of attempts at settled messages, with their class: a copy
    /// still queued must not leave.
    withdrawn: Vec<(Priority, [u8; SHA256_LEN])>,
}

impl Default for Holds {
    fn default() -> Self {
        Self {
            held: BTreeMap::new(),
            proofs: BTreeMap::new(),
            watched: BTreeMap::new(),
            closed: false,
            next_id: 0,
            spacing: PROOF_WAIT,
            withdrawn: Vec::new(),
        }
    }
}

impl Holds {
    /// Spaces attempts from `spacing`, the proof wait, for attempts made from
    /// now on.
    pub const fn set_spacing(&mut self, spacing: Millis) {
        self.spacing = spacing;
    }

    /// Holds `payload` for `to`, in `class`, from `now` for `hold`. The first
    /// attempt may be made at once, and the first path asked for after
    /// [`PATH_ASK_INTERVAL`]: the caller asks at once if it has no path.
    ///
    /// # Errors
    ///
    /// [`SendError::PayloadTooLarge`] above [`HELD_PAYLOAD_MAX`],
    /// [`SendError::HoldFull`] past either bound, or [`SendError::Closed`]
    /// once [`Holds::close`] was called.
    pub fn hold(
        &mut self,
        to: Destination,
        class: Priority,
        payload: &[u8],
        hold: Millis,
        now: Millis,
    ) -> Result<(HeldId, SendReceipt), SendError> {
        if payload.len() > HELD_PAYLOAD_MAX {
            return Err(SendError::PayloadTooLarge {
                max: HELD_PAYLOAD_MAX,
            });
        }
        if self.closed {
            return Err(SendError::Closed);
        }
        self.expire(now);
        if self.held.len() >= HELD_MAX || self.held_for(&to) >= HELD_PER_DESTINATION_MAX {
            return Err(SendError::HoldFull);
        }
        let (receipt, resolver) = SendReceipt::tracked();
        let id = HeldId(to, self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        let held = Held {
            class,
            payload: payload.to_vec(),
            until: now.saturating_add(hold),
            attempts: 0,
            next: now,
            hashes: Vec::new(),
            signer: None,
            link: None,
            resolver,
        };
        self.held.insert(id, held);
        self.watched.entry(to).or_insert_with(|| Watch {
            ask: now.saturating_add(PATH_ASK_INTERVAL),
            heard: 0,
        });
        Ok((id, receipt))
    }

    /// `to`'s announce made at `emission` arrived and is newer than its
    /// path. Returns whether it is also newer than any heard from `to` while
    /// held for, so it may release messages: a replay of one heard already
    /// releases nothing (ADR 0012).
    pub fn appeared(&mut self, to: &Destination, emission: u64) -> bool {
        let Some(watch) = self.watched.get_mut(to) else {
            return false;
        };
        let newer = emission > watch.heard;
        watch.heard = watch.heard.max(emission);
        newer
    }

    /// Messages held for `to`.
    pub fn held_for(&self, to: &Destination) -> usize {
        self.range(to).count()
    }

    fn range(&self, to: &Destination) -> impl Iterator<Item = (&HeldId, &Held)> {
        self.held.range(HeldId(*to, 0)..=HeldId(*to, u64::MAX))
    }

    /// The messages for `to` that may be attempted at `now`, oldest first, at
    /// most [`RELEASED_MAX`]: still held, spaced from its last attempt, and
    /// not still on a link. After the last attempt the hold ends just as the
    /// next would be due, so no more than [`ATTEMPTS_MAX`] are ever made.
    pub fn due(&self, to: &Destination, now: Millis) -> Vec<HeldId> {
        self.range(to)
            .filter(|(_, held)| now < held.until && held.next <= now && !held.link_pending())
            .map(|(id, _)| *id)
            .take(RELEASED_MAX)
            .collect()
    }

    /// A held message's class and payload.
    pub fn message(&self, id: HeldId) -> Option<(Priority, &[u8])> {
        self.held
            .get(&id)
            .map(|held| (held.class, held.payload.as_slice()))
    }

    /// An attempt at `id` went out at `now` as the single packet with
    /// `hash`, whose proof `signer` signs.
    pub fn attempted_single(
        &mut self,
        id: HeldId,
        hash: [u8; SHA256_LEN],
        signer: &IdentityPublic,
        now: Millis,
    ) {
        if let Some(held) = self.counted(id, now) {
            held.hashes.push(hash);
            held.signer = Some(*signer);
            self.proofs.insert(proof_destination(&hash), id);
        }
    }

    /// An attempt at `id` went out at `now` on the recipient's link, whose
    /// acknowledgement settles `receipt`.
    pub fn attempted_link(&mut self, id: HeldId, receipt: SendReceipt, now: Millis) {
        if let Some(held) = self.counted(id, now) {
            held.link = Some(receipt);
        }
    }

    /// Counts an attempt at `id` made at `now`. The next waits the spacing,
    /// doubled for each attempt before; after the last, the hold ends once
    /// that spacing has passed, so a late proof can still settle it.
    fn counted(&mut self, id: HeldId, now: Millis) -> Option<&mut Held> {
        let spacing = self.spacing;
        let held = self.held.get_mut(&id)?;
        let doubled = 1_u64
            .checked_shl(u32::from(held.attempts))
            .map_or(u64::MAX, |factor| spacing.0.saturating_mul(factor));
        held.attempts = held.attempts.saturating_add(1);
        held.next = now.saturating_add(Millis(doubled.min(ATTEMPT_SPACING_MAX.0)));
        if held.attempts >= ATTEMPTS_MAX {
            held.until = held.until.min(held.next);
        }
        Some(held)
    }

    /// Settles the messages whose latest attempt went on a link that has
    /// acknowledged it. One whose link closed first stays held.
    pub fn settle_links(&mut self) {
        let acknowledged: Vec<HeldId> = self
            .held
            .iter()
            .filter(|(_, held)| {
                held.link
                    .as_ref()
                    .is_some_and(|receipt| receipt.delivery() == Delivery::Delivered)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in acknowledged {
            self.settle(id, true);
        }
    }

    /// Forgets the messages whose hold has ended at `now`, leaving their
    /// receipts unconfirmed.
    pub fn expire(&mut self, now: Millis) {
        let ended: Vec<HeldId> = self
            .held
            .iter()
            .filter(|(_, held)| held.until <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in ended {
            self.settle(id, false);
        }
    }

    /// Forgets every held message, leaving their receipts unconfirmed, and
    /// holds nothing more: the node has closed.
    pub fn close(&mut self) {
        self.closed = true;
        let all: Vec<HeldId> = self.held.keys().copied().collect();
        for id in all {
            self.settle(id, false);
        }
    }

    /// Forgets `id`, settling its receipt as delivered or, by dropping its
    /// resolver, unconfirmed, and withdraws its attempts.
    fn settle(&mut self, id: HeldId, delivered: bool) {
        let Some(held) = self.held.remove(&id) else {
            return;
        };
        for hash in &held.hashes {
            self.proofs.remove(&proof_destination(hash));
            self.withdrawn.push((held.class, *hash));
        }
        if self.held_for(&id.destination()) == 0 {
            self.watched.remove(&id.destination());
        }
        if delivered {
            held.resolver.delivered();
        }
    }

    /// The attempts at messages settled since the last call, with their
    /// class: any copy still queued is to be dropped.
    pub fn take_withdrawn(&mut self) -> Vec<(Priority, [u8; SHA256_LEN])> {
        core::mem::take(&mut self.withdrawn)
    }

    /// The destinations held for whose path is to be asked for at `now`.
    /// Each is asked again [`PATH_ASK_INTERVAL`] later.
    pub fn paths_to_ask(&mut self, now: Millis) -> Vec<Destination> {
        let mut due = Vec::new();
        for (to, watch) in &mut self.watched {
            if watch.ask <= now {
                watch.ask = now.saturating_add(PATH_ASK_INTERVAL);
                due.push(*to);
            }
        }
        due
    }

    /// When a hold next ends or a path is next to be asked for.
    pub fn next_wake(&self) -> Option<Millis> {
        let ends = self.held.values().map(|held| held.until);
        ends.chain(self.watched.values().map(|watch| watch.ask))
            .min()
    }

    /// Messages held.
    pub fn len(&self) -> usize {
        self.held.len()
    }

    /// Whether no message is held.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}
