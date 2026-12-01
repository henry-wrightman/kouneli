//! The node's own announces (spec §8, decision register D30, D44). Each is
//! signed once and queued on the interfaces it is for, and the node keeps
//! the last one it sent on each interface. A path request is answered with
//! the one last sent on its interface, which a neighbour there that heard it
//! takes as a duplicate, so answering spends no signature and none of the
//! destination's announce rate at that neighbour (D20).

use kouneli_crypto::fill_random;
use kouneli_route::Millis;
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::{
    EMISSION_RANDOM_LEN, NameHash, Packet, SignedAnnounce, destination_hash, random_hash_at,
    sign_announce,
};

use super::Engine;

impl Engine {
    /// Signs a fresh announce for `name` and queues it on `interfaces`. An
    /// interface that has just opened gets a fresh one too, within its pace
    /// (D133): a neighbour that heard an earlier announce over a connection
    /// that has since closed would take a copy of it as a duplicate and keep
    /// its old path.
    pub(super) fn announce_fresh(
        &mut self,
        name: NameHash,
        interfaces: &[InterfaceId],
        now: Millis,
    ) {
        let Some(signed) = self.sign_announce(name, now) else {
            return;
        };
        // Every open interface gets it, so no change to its data waits. With
        // none open, opening one announces it anyway.
        if interfaces.len() == self.interfaces.len() {
            self.announce_data.changed.retain(|n| n != name.as_bytes());
        }
        for interface in interfaces {
            self.announced
                .insert((signed.destination(), *interface), signed.clone());
            self.queue_announce(&signed, *interface, 0);
        }
    }

    /// Announces `name` on `interface`, which has just opened: freshly
    /// signed while the pace for opening interfaces allows, otherwise the
    /// one signed last goes out again. So peers connecting and leaving cost
    /// at most a signature a second once the burst is spent, and can't run
    /// the emission times ahead or make the driver store them often (D133).
    pub(super) fn announce_opened(&mut self, name: NameHash, interface: InterfaceId, now: Millis) {
        let destination = destination_hash(&name, &self.identity);
        let latest = (!self.open_pace.allows(now))
            .then(|| self.latest.get(&destination).cloned())
            .flatten();
        let Some(signed) = latest else {
            self.open_pace.spend(now);
            self.announce_fresh(name, &[interface], now);
            return;
        };
        self.announced
            .insert((destination, interface), signed.clone());
        self.queue_announce(&signed, interface, 0);
    }

    /// Queues the announce for `name` last sent on `interface` again, with
    /// this context byte, which isn't signed. With none sent there yet, a
    /// fresh one is signed and kept for `interface`.
    pub(super) fn announce_latest(
        &mut self,
        name: NameHash,
        interface: InterfaceId,
        context: u8,
        now: Millis,
    ) {
        let key = (destination_hash(&name, &self.identity), interface);
        let signed = match self.announced.get(&key).cloned() {
            Some(signed) => signed,
            None => {
                let Some(signed) = self.sign_announce(name, now) else {
                    return;
                };
                self.announced.insert(key, signed.clone());
                signed
            }
        };
        self.queue_announce(&signed, interface, context);
    }

    /// Signs an announce for `name` made at `now`. A time is used up only
    /// once randomness has been drawn, so a failure leaves nothing to store.
    pub(super) fn sign_announce(&mut self, name: NameHash, now: Millis) -> Option<SignedAnnounce> {
        let mut random = [0_u8; EMISSION_RANDOM_LEN];
        fill_random(&mut random).ok()?;
        let time = self.emission.next(now)?;
        let random = random_hash_at(random, time)?;
        // Kouneli mode's field while the node offers it (ADR 0013), then the
        // application's data (ADR 0018).
        let app_data = self.app_data_for(&name);
        let signed = sign_announce(&self.keys, &name, &random, None, &app_data).ok()?;
        self.announce_data.pace.spend(now);
        self.latest.insert(signed.destination(), signed.clone());
        Some(signed)
    }

    /// Announces every destination but `ami.node` on every interface when
    /// the periodic announce is due, then whatever changes the pace allows.
    pub(super) fn tick_announces(&mut self, now: Millis) {
        if now >= self.next_announce {
            self.next_announce = now.saturating_add(super::ANNOUNCE_INTERVAL);
            let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
            for name in self.timed_names() {
                self.announce_fresh(name, &interfaces, now);
            }
        }
        self.announce_changes(now);
    }

    /// Unix time is `unix_secs` at `now`, for announces' emission times
    /// (spec §8, D58). Until a driver says, the node counts on from the
    /// last time instead. Say again whenever the clock may have been set.
    pub fn set_unix_time(&mut self, now: Millis, unix_secs: u64) {
        self.emission.set_unix_time(now, unix_secs);
    }

    /// The driver stores emission times across restarts, and last stored
    /// `stored`. From now on frames wait while the latest time used is past
    /// the one stored: see [`Engine::emission_to_store`].
    pub fn keep_emission_times(&mut self, stored: u64) {
        self.emission.keep(stored);
    }

    /// The emission time to store before any more frames leave, if the
    /// driver keeps them and a time past the one stored has been used: that
    /// time plus [`crate::EMISSION_RESERVE`], so the driver writes again
    /// only once the reserve is used up.
    #[must_use]
    pub fn emission_to_store(&self) -> Option<u64> {
        self.emission.to_store()
    }

    /// The driver has stored emission time `time`.
    pub fn emission_stored(&mut self, time: u64) {
        self.emission.stored(time);
    }

    pub(super) fn queue_announce(
        &mut self,
        signed: &SignedAnnounce,
        interface: InterfaceId,
        context: u8,
    ) {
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
