//! Kouneli mode in the engine (spec §11, ADR 0013, D87). Off by default. When a
//! node offers capabilities:
//!
//! - every announce it makes opens with the capability field;
//! - it registers `ami.node`, announced when turned on, every 6 hours and
//!   in answer to a path request with a freshly signed announce, but not on
//!   the 10-minute timer nor when an interface opens;
//! - it reads what its peers offer from their newest announces;
//! - messages to `ami.node` go to Kouneli mode, never to an application stream:
//!   group delivery's stage 2 key messages (`group_keys`), or dropped and
//!   counted.

use std::collections::BTreeMap;

use kouneli_mode::{
    AirTiming, Capabilities, Exchange, FIELD_LEN, NODE_ANNOUNCE_INTERVAL, Peers, ProofBudget,
    field, read_field,
};
use kouneli_route::Millis;
use kouneli_types::{Aspect, Destination, IdentityHash, InterfaceId};
use kouneli_wire::{
    CONTEXT_PATH_RESPONSE, NameHash, SignedAnnounce, VerifiedAnnounce, destination_hash,
};

use super::Engine;

/// How long a fresh answer to path requests for `ami.node` is reused, on
/// any interface, so a peer asking on many interfaces gets one signature a
/// minute, not one for each.
const ANSWER_REUSE: Millis = Millis(60_000);

/// Kouneli mode's state in the engine.
#[derive(Debug)]
pub(super) struct KouneliMode {
    pub(super) offered: Capabilities,
    on: bool,
    /// The field this node's announces open with, while it offers anything.
    field: Option<[u8; FIELD_LEN]>,
    pub(super) peers: Peers,
    /// `ami.node`'s destination and name, reserved for Kouneli mode whether it
    /// is on or not.
    pub(super) node: Option<(Destination, NameHash)>,
    /// Whether `ami.node` waits for an interface to be first announced on.
    announce_pending: bool,
    next_node_announce: Millis,
    /// A fresh answer to path requests for `ami.node`, and when it was signed.
    answer: Option<(SignedAnnounce, Millis)>,
    /// Messages to `ami.node` dropped: of an unknown version or type, or
    /// while the node offers nothing that takes them.
    dropped: u64,
    /// The application's groups, kept whether Kouneli mode is on or not, and
    /// their keys, kept only while it is.
    pub(super) exchange: Exchange,
    /// The timing of each open interface its driver gave one: those that
    /// may carry group packets (D90).
    pub(super) airs: BTreeMap<InterfaceId, AirTiming>,
    /// Each LoRa interface's airtime left for group proofs, kept whether
    /// Kouneli mode is on or not, so turning it off and on refills nothing.
    pub(super) proof_budgets: BTreeMap<InterfaceId, ProofBudget>,
    /// Group proofs waiting for their slots.
    pub(super) slot_proofs: Vec<super::group_member::SlotProof>,
    /// The group packet waiting to leave, or for its proofs, on each LoRa
    /// interface: one at a time, as the sender is silent until its deadline.
    pub(super) group_waits: BTreeMap<InterfaceId, super::group_wait::GroupWait>,
}

impl KouneliMode {
    /// Kouneli mode off, for the node with `identity`.
    pub(super) fn new(identity: &IdentityHash) -> Self {
        let node = node_name().map(|name| (destination_hash(&name, identity), name));
        Self {
            offered: Capabilities::NONE,
            on: false,
            field: None,
            peers: Peers::new(),
            node,
            announce_pending: false,
            next_node_announce: Millis(0),
            answer: None,
            dropped: 0,
            exchange: Exchange::new(*identity),
            airs: BTreeMap::new(),
            proof_budgets: BTreeMap::new(),
            slot_proofs: Vec::new(),
            group_waits: BTreeMap::new(),
        }
    }
}

/// `ami.node`'s name hash.
pub(super) fn node_name() -> Option<NameHash> {
    Aspect::new(kouneli_mode::NODE_ASPECT)
        .ok()
        .map(|aspect| NameHash::of(&aspect))
}

fn interval() -> u64 {
    u64::try_from(NODE_ANNOUNCE_INTERVAL.as_millis()).unwrap_or(u64::MAX)
}

impl Engine {
    /// Offers `offered` in Kouneli mode from `now`, or turns Kouneli mode off when
    /// it is empty (ADR 0013).
    ///
    /// - Turning it on registers `ami.node` and announces it on every
    ///   interface, or on the first to open if none is open yet.
    /// - Changing what it offers announces `ami.node` afresh, so peers read
    ///   the newer field.
    /// - Turning it off forgets `ami.node` and what peers offer, and
    ///   announces the node's other destinations afresh without the field.
    ///   `ami.node`'s answers are always signed afresh, so the copies kept
    ///   of its announces are never sent again.
    ///
    /// A node offers a capability only once it implements it (ADR 0013).
    /// Outside tests a node turns this on through its options, which
    /// requires stored emission times (D90, D96).
    pub fn set_kouneli_mode(&mut self, offered: Capabilities, now: Millis) {
        let Some((destination, name)) = self.kouneli_mode.node else {
            return;
        };
        // Every announce carries the field, so none signed is sent again (D133).
        if offered != self.kouneli_mode.offered {
            self.latest.clear();
        }
        if offered.is_empty() {
            if self.kouneli_mode.on {
                self.kouneli_mode_off(destination, now);
            }
            return;
        }
        self.kouneli_mode.offered = offered;
        self.kouneli_mode.on = true;
        self.kouneli_mode.field = Some(field(offered));
        self.kouneli_mode.answer = None;
        self.destinations.insert(destination, name);
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        // With no interface open, signing now would spend an emission time
        // on an announce that goes nowhere.
        self.kouneli_mode.announce_pending = interfaces.is_empty();
        if !interfaces.is_empty() {
            self.announce_fresh(name, &interfaces, now);
        }
        self.kouneli_mode.next_node_announce = now.saturating_add(Millis(interval()));
    }

    fn kouneli_mode_off(&mut self, destination: Destination, now: Millis) {
        let mut old = core::mem::replace(&mut self.kouneli_mode, KouneliMode::new(&self.identity));
        old.exchange.forget_keys();
        self.kouneli_mode.dropped = old.dropped;
        self.kouneli_mode.exchange = old.exchange;
        self.kouneli_mode.airs = old.airs;
        self.kouneli_mode.proof_budgets = old.proof_budgets;
        self.destinations.remove(&destination);
        // Peers learn the field is gone from the next announces, made now.
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        for name in self.timed_names() {
            self.announce_fresh(name, &interfaces, now);
        }
    }

    /// Registers `destination` for `name`, unless the name is `ami.node`'s,
    /// which only Kouneli mode registers. True if it is newly registered.
    pub(super) fn claim(&mut self, destination: Destination, name: NameHash) -> bool {
        if self.kouneli_mode.node.is_some_and(|(_, node)| node == name) {
            return false;
        }
        self.destinations.insert(destination, name).is_none()
    }

    /// Whether the node has destinations announced on the 10-minute timer.
    pub(super) fn has_timed_names(&self) -> bool {
        self.destinations.len() > usize::from(self.kouneli_mode.on)
    }

    /// Gives open `interface` its LoRa timing, from its driver, which makes
    /// it one a group packet may go on if it also allows encryption (ADR
    /// 0016 decision 4, D90). Kept until the interface closes. Returns
    /// false, keeping nothing, for an interface that isn't open.
    pub fn set_air_timing(&mut self, interface: InterfaceId, timing: AirTiming) -> bool {
        let open = self.interfaces.contains(&interface);
        if open {
            self.kouneli_mode.airs.insert(interface, timing);
        }
        open
    }

    /// `interface`'s LoRa timing, if its driver gave one.
    #[must_use]
    pub fn air_timing(&self, interface: InterfaceId) -> Option<AirTiming> {
        self.kouneli_mode.airs.get(&interface).copied()
    }

    /// What this node offers in Kouneli mode.
    #[must_use]
    pub const fn kouneli_mode(&self) -> Capabilities {
        self.kouneli_mode.offered
    }

    /// `ami.node`'s destination, while this node offers Kouneli mode.
    #[must_use]
    pub fn kouneli_node(&self) -> Option<Destination> {
        self.kouneli_mode
            .node
            .filter(|_| self.kouneli_mode.on)
            .map(|(destination, _)| destination)
    }

    /// What `peer` offers, from its newest announce heard while this node
    /// offers Kouneli mode.
    #[must_use]
    pub fn peer_capabilities(&self, peer: &IdentityHash) -> Capabilities {
        self.kouneli_mode.peers.get(peer)
    }

    /// Messages to `ami.node` dropped for an unknown version or type, or
    /// while the node offers nothing that takes them.
    #[must_use]
    pub const fn kouneli_mode_dropped(&self) -> u64 {
        self.kouneli_mode.dropped
    }

    /// The app data this node's announces carry: the field, or nothing.
    pub(super) fn announce_app_data(&self) -> &[u8] {
        self.kouneli_mode
            .field
            .as_ref()
            .map_or(&[], |field| field.as_slice())
    }

    /// The names announced on the 10-minute timer and when an interface
    /// opens: every destination but `ami.node`.
    pub(super) fn timed_names(&self) -> Vec<NameHash> {
        let node = self.kouneli_mode.node.map(|(destination, _)| destination);
        self.destinations
            .iter()
            .filter(|(destination, _)| Some(**destination) != node)
            .map(|(_, name)| *name)
            .collect()
    }

    /// Announces `ami.node` on every interface when it is due, or for the
    /// first time once an interface has opened.
    pub(super) fn tick_kouneli_mode(&mut self, now: Millis) {
        let Some((_, name)) = self.kouneli_mode.node.filter(|_| self.kouneli_mode.on) else {
            return;
        };
        self.settle_group_waits(now);
        self.send_keys(now);
        let first = self.kouneli_mode.announce_pending && !self.interfaces.is_empty();
        if !first && now < self.kouneli_mode.next_node_announce {
            return;
        }
        self.kouneli_mode.announce_pending = false;
        self.kouneli_mode.next_node_announce = now.saturating_add(Millis(interval()));
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        self.announce_fresh(name, &interfaces, now);
    }

    /// When `ami.node` is next announced, if this node offers Kouneli mode: at
    /// once if it waited for an interface and one has opened.
    pub(super) fn kouneli_mode_wake(&self) -> u64 {
        if !self.kouneli_mode.on {
            return u64::MAX;
        }
        if self.kouneli_mode.announce_pending && !self.interfaces.is_empty() {
            return 0;
        }
        // Keys kept while groups isn't offered are sent nothing for.
        let keys = (self.kouneli_mode.offered.contains(Capabilities::GROUPS))
            .then(|| self.kouneli_mode.exchange.next_wake())
            .flatten()
            .unwrap_or(u64::MAX);
        self.kouneli_mode
            .next_node_announce
            .0
            .min(keys)
            .min(self.group_proofs_wake())
            .min(self.group_waits_wake())
    }

    /// Whether `destination` is `ami.node`, which only Kouneli mode takes
    /// messages for, whether it is on or not: a link opened to it before
    /// Kouneli mode was turned off still never reaches a stream.
    pub(super) fn is_kouneli_node(&self, destination: &Destination) -> bool {
        self.kouneli_mode
            .node
            .is_some_and(|(node, _)| node == *destination)
    }

    /// Answers a path request for `ami.node` on `interface` with a freshly
    /// signed announce, so a peer whose path expired, and that still has the
    /// last one in its duplicate cache, isn't refused it (ADR 0013). One
    /// signed in the last minute is reused on any interface, so asking on
    /// many interfaces costs one signature and one emission time a minute.
    pub(super) fn answer_kouneli_node(&mut self, interface: InterfaceId, now: Millis) {
        let Some((destination, name)) = self.kouneli_mode.node.filter(|_| self.kouneli_mode.on)
        else {
            return;
        };
        let recent = self.kouneli_mode.answer.as_ref();
        let reuse = recent.filter(|(_, at)| now < at.saturating_add(ANSWER_REUSE));
        let signed = match reuse.map(|(signed, _)| signed.clone()) {
            Some(signed) => signed,
            None => {
                let Some(signed) = self.sign_announce(name, now) else {
                    return;
                };
                self.kouneli_mode.answer = Some((signed.clone(), now));
                signed
            }
        };
        self.announced
            .insert((destination, interface), signed.clone());
        self.queue_announce(&signed, interface, CONTEXT_PATH_RESPONSE);
    }

    /// Records what a peer's verified announce offers, while this node
    /// offers Kouneli mode. A peer that offers *groups* may be due a key now.
    pub(super) fn observe_capabilities(&mut self, announce: &VerifiedAnnounce<'_>, now: Millis) {
        if !self.kouneli_mode.on {
            return;
        }
        let offered = read_field(&super::announce_data::signed_app_data(announce));
        let peer = announce.identity_hash();
        self.kouneli_mode
            .peers
            .observe(peer, announce.emission_time(), offered);
        if offered.contains(Capabilities::GROUPS) {
            self.send_keys(now);
        }
    }

    /// Counts a message to `ami.node` dropped.
    pub(super) fn drop_kouneli_message(&mut self) {
        self.kouneli_mode.dropped = self.kouneli_mode.dropped.saturating_add(1);
    }
}
