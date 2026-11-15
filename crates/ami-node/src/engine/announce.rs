//! The node's own announces (spec §8, decision register D30, D44). Each is
//! signed once, queued on the interfaces it is for, and kept as its
//! destination's latest; a path request is answered with that latest one.
//! A neighbour that has heard it takes it as a duplicate, so answering a
//! request spends no signature and none of the destination's announce rate
//! at that neighbour (D20).

use ami_crypto::fill_random;
use ami_types::InterfaceId;
use ami_types::limits::MTU;
use ami_wire::{
    NameHash, Packet, RANDOM_HASH_LEN, SignedAnnounce, destination_hash, sign_announce,
};

use super::Engine;

impl Engine {
    /// Signs a fresh announce for `name` and queues it on `interfaces`. An
    /// interface that has just opened gets a fresh one too: a neighbour
    /// that heard an earlier announce over a connection that has since
    /// closed would take a copy of it as a duplicate and keep its old path.
    pub(super) fn announce_fresh(&mut self, name: NameHash, interfaces: &[InterfaceId]) {
        let Some(signed) = self.sign_announce(name) else {
            return;
        };
        for interface in interfaces {
            self.queue_announce(&signed, *interface, 0);
        }
    }

    /// Queues `name`'s latest announce on `interface`, signing one if there
    /// is none yet, with this context byte, which isn't signed.
    pub(super) fn announce_latest(&mut self, name: NameHash, interface: InterfaceId, context: u8) {
        let destination = destination_hash(&name, &self.identity);
        let latest = self.announced.get(&destination).cloned();
        let Some(signed) = latest.or_else(|| self.sign_announce(name)) else {
            return;
        };
        self.queue_announce(&signed, interface, context);
    }

    /// A fresh announce for `name`, kept as its latest.
    fn sign_announce(&mut self, name: NameHash) -> Option<SignedAnnounce> {
        let mut random = [0_u8; RANDOM_HASH_LEN];
        fill_random(&mut random).ok()?;
        let signed = sign_announce(&self.keys, &name, &random, None, &[]).ok()?;
        self.announced.insert(signed.destination(), signed.clone());
        Some(signed)
    }

    fn queue_announce(&mut self, signed: &SignedAnnounce, interface: InterfaceId, context: u8) {
        let queued = Packet {
            context,
            ..signed.packet()
        }
        .encode(MTU)
        .is_ok_and(|bytes| self.outbound.push_announce((interface, bytes)));
        if !queued {
            self.announces_dropped = self.announces_dropped.saturating_add(1);
        }
    }
}
