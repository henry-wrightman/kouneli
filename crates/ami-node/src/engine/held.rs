//! Messages held for a recipient (spec §12, ADR 0012, decision register
//! D77): the first attempt at once if a path is known, and another each time
//! the recipient's newer announce arrives, while the hold asks for a path
//! itself. An attempt goes on an open link to the recipient or as a single
//! packet, and never opens a link. A settled message's attempts still
//! queued are dropped, so none leaves after its receipt is settled.

use ami_delivery::HeldId;
use ami_link::ProofPacket;
use ami_route::{AnnounceOutcome, Millis};
use ami_types::limits::MTU;
use ami_types::{Destination, Priority, SendError, SendReceipt};
use ami_wire::{Packet, packet_hash};

use super::Engine;
use super::send::{Route, Sent};

impl Engine {
    /// Holds `payload` for `to`, in `class`, for `hold` from `now`, and
    /// tries it at once if a path is known; otherwise asks for one. Never
    /// refused for want of a path: the message waits for `to`'s announce.
    ///
    /// # Errors
    ///
    /// [`SendError::PayloadTooLarge`], or [`SendError::HoldFull`] when `to`
    /// or the node holds as many messages as it may.
    pub fn send_held(
        &mut self,
        to: &Destination,
        class: Priority,
        payload: &[u8],
        hold: Millis,
        now: Millis,
    ) -> Result<SendReceipt, SendError> {
        let held = self.holds.hold(*to, class, payload, hold, now);
        self.withdraw_settled();
        let (id, receipt) = held?;
        if self.attempt_held(id, None, now) == Err(SendError::NoPath) {
            self.request_path(to, now);
        }
        Ok(receipt)
    }

    /// `to`'s announce made at `emission` arrived on `via` with `outcome`.
    /// One newer than its path and than any heard while held for is the
    /// recipient appearing, and releases what is held for it: along its
    /// path, or along the announce's own route if the router kept the old
    /// path, as a recipient that moved is heard over more hops. A replay of
    /// one heard already releases nothing, whatever its route.
    pub(super) fn release_held(
        &mut self,
        to: &Destination,
        (outcome, emission): (AnnounceOutcome, u64),
        via: Route,
        now: Millis,
    ) {
        let via = match outcome {
            AnnounceOutcome::New | AnnounceOutcome::Replaced => None,
            AnnounceOutcome::Kept => Some(via),
            _ => return,
        };
        if !self.holds.appeared(to, emission) {
            return;
        }
        for id in self.holds.due(to, now) {
            let _ = self.attempt_held(id, via, now);
        }
    }

    /// Makes an attempt at `id` along `via`, or its path. An attempt the
    /// node can't send isn't counted.
    fn attempt_held(
        &mut self,
        id: HeldId,
        via: Option<Route>,
        now: Millis,
    ) -> Result<(), SendError> {
        let Some((class, payload)) = self
            .holds
            .message(id)
            .map(|(class, payload)| (class, payload.to_vec()))
        else {
            return Ok(());
        };
        match self.route_send(&id.destination(), class, &payload, via, now)? {
            Sent::Link(receipt) => self.holds.attempted_link(id, receipt, now),
            Sent::Single(hash, signer, _) => self.holds.attempted_single(id, hash, &signer, now),
        }
        Ok(())
    }

    /// Ends the holds due by `now`, asks for paths to those still held, and
    /// settles what links acknowledged.
    pub(super) fn tick_holds(&mut self, now: Millis) {
        self.holds.expire(now);
        self.settle_held_links();
        for to in self.holds.paths_to_ask(now) {
            self.request_path(&to, now);
        }
    }

    /// Settles the held messages whose links acknowledged them.
    pub(super) fn settle_held_links(&mut self) {
        self.holds.settle_links();
        self.withdraw_settled();
    }

    /// Takes `proof` if it proves an attempt at a held message.
    pub(super) fn prove_held(&mut self, proof: &ProofPacket, now: Millis) -> bool {
        let proven = self.holds.prove(proof, now);
        self.withdraw_settled();
        proven
    }

    /// Drops every attempt still queued at a message that is settled.
    fn withdraw_settled(&mut self) {
        let withdrawn = self.holds.take_withdrawn();
        for class in Priority::ALL {
            let hashes: Vec<_> = withdrawn
                .iter()
                .filter(|(of, _)| *of == class)
                .map(|(_, hash)| *hash)
                .collect();
            if hashes.is_empty() {
                continue;
            }
            self.outbound.withdraw(class, |bytes| {
                Packet::parse(bytes, MTU).is_ok_and(|packet| hashes.contains(&packet_hash(&packet)))
            });
        }
    }

    /// Gives up on every held message, leaving their receipts unconfirmed,
    /// as the node closes (spec §12). None is attempted after, and later
    /// held sends are refused as [`SendError::Closed`].
    pub fn abandon_held(&mut self) {
        self.holds.close();
        self.withdraw_settled();
    }

    /// Messages held for their recipients (ADR 0012).
    #[must_use]
    pub fn held(&self) -> usize {
        self.holds.len()
    }
}
