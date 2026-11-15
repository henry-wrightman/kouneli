//! The node's own announces (spec §8, decision register D30, D44). Each is
//! signed once and queued on the interfaces it is for, and the node keeps
//! the last one it sent on each interface. A path request is answered with
//! the one last sent on its interface, which a neighbour there that heard it
//! takes as a duplicate, so answering spends no signature and none of the
//! destination's announce rate at that neighbour (D20).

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
            self.announced
                .insert((signed.destination(), *interface), signed.clone());
            self.queue_announce(&signed, *interface, 0);
        }
    }

    /// Queues the announce for `name` last sent on `interface` again, with
    /// this context byte, which isn't signed. With none sent there yet, a
    /// fresh one is signed and kept for `interface`.
    pub(super) fn announce_latest(&mut self, name: NameHash, interface: InterfaceId, context: u8) {
        let key = (destination_hash(&name, &self.identity), interface);
        let signed = match self.announced.get(&key).cloned() {
            Some(signed) => signed,
            None => {
                let Some(signed) = self.sign_announce(name) else {
                    return;
                };
                self.announced.insert(key, signed.clone());
                signed
            }
        };
        self.queue_announce(&signed, interface, context);
    }

    fn sign_announce(&self, name: NameHash) -> Option<SignedAnnounce> {
        let mut random = [0_u8; RANDOM_HASH_LEN];
        fill_random(&mut random).ok()?;
        sign_announce(&self.keys, &name, &random, None, &[]).ok()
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
