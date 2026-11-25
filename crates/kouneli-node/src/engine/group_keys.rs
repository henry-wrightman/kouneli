//! Group delivery's stage 2 keys in the engine (ADR 0016, D87). The engine
//! keeps the groups the application defined. While it offers the *groups*
//! capability, it gives its key for each to every other member that offers
//! it too, by a key message to the member's `ami.node`, and answers the key
//! messages it takes. Group packets come with part 2.

use kouneli_mode::{Capabilities, Taken};
use kouneli_route::Millis;
use kouneli_types::{Destination, GroupId, InterfaceId, SendError};
use kouneli_wire::destination_hash;

use super::Engine;

impl Engine {
    /// Records that the application defined `group` with `members`, and
    /// sends its key to the members due it. Past the node's bounds on
    /// groups and members, which the application's own match (§12), the
    /// group isn't recorded.
    pub fn define_group(&mut self, group: GroupId, members: &[Destination], now: Millis) {
        if self.kouneli_mode.exchange.define(group, members) {
            self.send_keys(now);
        }
    }

    /// Forgets `group`, and every key sent or held for it.
    pub fn forget_group(&mut self, group: &GroupId) {
        self.kouneli_mode.exchange.forget(group);
    }

    /// The members of `group` that accepted this node's key for it, as at
    /// `now`.
    #[must_use]
    pub fn group_expected(&self, group: &GroupId, now: Millis) -> Vec<Destination> {
        self.kouneli_mode.exchange.expected(group, now.0)
    }

    /// Keys this node holds for `group`, from its other members.
    #[must_use]
    pub fn group_keys_held(&self, group: &GroupId) -> usize {
        self.kouneli_mode.exchange.held(group)
    }

    pub(super) fn offers_groups(&self) -> bool {
        self.kouneli_mode.offered.contains(Capabilities::GROUPS)
    }

    /// Makes the keys due, each at an emission time, and sends each key
    /// message due at `now` to a member whose identity this node knows,
    /// that offers *groups* and has a path from its `ami.node`. Without the
    /// member's identity or that path, it asks for a path to the member or
    /// its `ami.node` (ADR 0013). Those that can't be reached yet are tried
    /// again on the next tick or announce.
    pub(super) fn send_keys(&mut self, now: Millis) {
        let Some((_, node)) = self.kouneli_mode.node.filter(|_| self.offers_groups()) else {
            return;
        };
        let (destinations, emission) = (&self.destinations, &mut self.emission);
        let mine = |d: &Destination| destinations.get(d).copied();
        self.kouneli_mode
            .exchange
            .make_keys(now.0, mine, || emission.next(now));
        for (group, member) in self.kouneli_mode.exchange.due(now.0) {
            let Some(peer) = self.router.identity(&member).map(|id| id.hash()) else {
                self.request_path(&member, now);
                continue;
            };
            let to = destination_hash(&node, &peer);
            if !self
                .kouneli_mode
                .peers
                .get(&peer)
                .contains(Capabilities::GROUPS)
            {
                continue;
            }
            if self.router.path(&to, now).is_none() {
                self.request_path(&to, now);
                continue;
            }
            let destinations = &self.destinations;
            let mine = |d: &Destination| destinations.get(d).copied();
            let exchange = &mut self.kouneli_mode.exchange;
            let Some(key) = exchange.key_message((&group, &member), peer, &self.keys, now.0, mine)
            else {
                continue;
            };
            // A send refused counts as sent: the key goes again within the
            // hour.
            let _ = self.route_send(&to, key.class, &key.message, now);
        }
    }

    /// Takes a message to `ami.node` that arrived on `interface`. Each
    /// signature check spends the interface's proofs budget and the node's
    /// (ADR 0013). A message of an unknown version or type, or any while
    /// the node doesn't offer *groups*, is dropped and counted.
    pub(super) fn take_kouneli_message(
        &mut self,
        message: &[u8],
        interface: InterfaceId,
        now: Millis,
    ) {
        let Some((_, node)) = self.kouneli_mode.node.filter(|_| self.offers_groups()) else {
            self.drop_kouneli_message();
            return;
        };
        let (destinations, router) = (&self.destinations, &mut self.router);
        let peers = &self.kouneli_mode.peers;
        let taken = self.kouneli_mode.exchange.take(
            message,
            &self.keys,
            || router.admit_proof_verification(interface, now),
            |sender| peers.emission(sender),
            |d| destinations.get(d).copied(),
        );
        let Taken::Answers(answers) = taken else {
            self.drop_kouneli_message();
            return;
        };
        // An answer with no path is lost, and a path asked for: the sender
        // resends within the hour.
        for answer in answers {
            let to = destination_hash(&node, &answer.to);
            let sent = self.route_send(&to, answer.class, &answer.message, now);
            if matches!(sent, Err(SendError::NoPath)) {
                self.request_path(&to, now);
            }
        }
    }
}
