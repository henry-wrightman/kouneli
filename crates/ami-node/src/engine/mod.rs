//! The node engine (decision register D30, D31): identity, destinations,
//! announces, single packets, links, duplicate suppression and outbound
//! priority, with no I/O. The caller hands it packets with the interface and time they
//! arrived, and takes frames to send.

mod ami_mode;
mod announce;
mod error;
mod forward;
mod group_keys;
mod held;
mod path;
mod plain;
mod proofs;
mod receive;
mod relay_link;
mod send;

use std::collections::{BTreeMap, BTreeSet};

use ami_core::Inboxes;
use ami_route::{Medium, Millis, ReverseTable, Router, RouterConfig};
use ami_types::limits::{ENCRYPTED_MDU, SEEN_PACKETS_MAX};
use ami_types::{Aspect, Destination, IdentityHash, InterfaceId, LinkQuality};
use ami_wire::{IdentityKeys, NameHash, SignedAnnounce, destination_hash};

use crate::budget::InboundBudget;
use crate::emission::EmissionClock;
use crate::links::Links;
use crate::outbound::Outbound;
use crate::path_requests::PathRequests;
use crate::path_waits::PathWaits;
use crate::relay_links::RelayLinks;
use ami_delivery::SeenPackets;
use ami_delivery::{Holds, Receipts};

pub use error::NodeError;
pub use forward::FORWARDED_MAX;

/// How often the node announces each destination again (*provisional*).
pub const ANNOUNCE_INTERVAL: Millis = Millis(10 * 60 * 1000);

/// The largest application payload in a single packet: the encrypted limit
/// less the class byte (D29).
pub const SINGLE_PAYLOAD_MAX: usize = ENCRYPTED_MDU - 1;

/// A node, with no I/O.
#[derive(Debug)]
pub struct Engine {
    keys: IdentityKeys,
    identity: IdentityHash,
    router: Router,
    inboxes: Inboxes,
    destinations: BTreeMap<Destination, NameHash>,
    /// The announce last sent for each destination on each interface (D44).
    announced: BTreeMap<(Destination, InterfaceId), SignedAnnounce>,
    interfaces: BTreeSet<InterfaceId>,
    next_announce: Millis,
    /// Emission times for its announces (D58).
    emission: EmissionClock,
    seen: SeenPackets,
    outbound: Outbound,
    budget: InboundBudget,
    announces_dropped: u64,
    links: Links,
    open_links: bool,
    forwarded: SeenPackets,
    relay_links: RelayLinks,
    reverses: ReverseTable,
    path_requests: PathRequests,
    path_waits: PathWaits,
    receipts: Receipts,
    holds: Holds,
    prove_deliveries: bool,
    /// When a driver last asked for frames (D39).
    flushed_at: Millis,
    ami_mode: ami_mode::AmiMode,
}

impl Engine {
    /// A node with these keys and routing settings, delivering into
    /// `inboxes`.
    ///
    /// # Errors
    ///
    /// [`NodeError::Config`] if the routing settings are out of range.
    pub fn new(
        keys: IdentityKeys,
        router: RouterConfig,
        inboxes: Inboxes,
    ) -> Result<Self, NodeError> {
        let identity = keys.public().hash();
        Ok(Self {
            keys,
            identity,
            router: Router::new(router).map_err(|_| NodeError::Config)?,
            inboxes,
            destinations: BTreeMap::new(),
            announced: BTreeMap::new(),
            interfaces: BTreeSet::new(),
            next_announce: Millis(0),
            emission: EmissionClock::default(),
            seen: SeenPackets::new(SEEN_PACKETS_MAX),
            outbound: Outbound::default(),
            budget: InboundBudget::default(),
            announces_dropped: 0,
            links: Links::new(),
            open_links: true,
            forwarded: SeenPackets::new(FORWARDED_MAX),
            relay_links: RelayLinks::default(),
            reverses: ReverseTable::default(),
            path_requests: PathRequests::new(),
            path_waits: PathWaits::default(),
            receipts: Receipts::default(),
            holds: Holds::default(),
            prove_deliveries: true,
            flushed_at: Millis(0),
            ami_mode: ami_mode::AmiMode::new(&identity),
        })
    }

    /// The node's identity.
    #[must_use]
    pub const fn identity(&self) -> IdentityHash {
        self.identity
    }

    /// Whether `to` is one of this node's destinations.
    #[must_use]
    pub fn is_local(&self, to: &Destination) -> bool {
        self.destinations.contains_key(to)
    }

    /// The node's destination for `aspect`, announced at `now` on every
    /// interface. The next periodic announce moves a full interval later.
    /// `ami.node` is Ami mode's: registering it registers nothing (ADR 0013).
    pub fn register(&mut self, aspect: &Aspect, now: Millis) -> Destination {
        let name = NameHash::of(aspect);
        let destination = destination_hash(&name, &self.identity);
        if self.claim(destination, name) {
            let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
            self.announce_fresh(name, &interfaces, now);
            self.next_announce = now.saturating_add(ANNOUNCE_INTERVAL);
        }
        destination
    }

    /// Opens an interface of `bitrate_bps`, `shared` for broadcast media,
    /// and announces every destination on it at once. Returns false if
    /// routing has no room for another interface.
    pub fn open_interface(
        &mut self,
        interface: InterfaceId,
        bitrate_bps: u64,
        shared: bool,
        now: Millis,
    ) -> bool {
        let medium = if shared {
            Medium::Shared
        } else {
            Medium::PointToPoint
        };
        if !self
            .router
            .open_interface(interface, bitrate_bps, medium, now)
        {
            return false;
        }
        self.interfaces.insert(interface);
        self.outbound.set_shared(self.interfaces.len() > 1);
        // The periodic announce keeps its time: opening an interface, which
        // a peer can make happen by connecting, mustn't put it off for the
        // others (D33).
        let names = self.timed_names();
        for name in names {
            self.announce_fresh(name, &[interface], now);
        }
        true
    }

    /// Forgets an interface that has closed, and anything queued for it.
    pub fn close_interface(&mut self, interface: InterfaceId) {
        self.interfaces.remove(&interface);
        self.outbound.set_shared(self.interfaces.len() > 1);
        self.router.remove_interface(interface);
        self.outbound.forget(interface);
        self.budget.forget(interface);
        self.links.close_interface(interface);
        self.relay_links.close_interface(interface);
        self.reverses.close_interface(interface);
        self.announced.retain(|(_, on), _| *on != interface);
        self.path_waits.forget(interface);
    }

    /// Whether a first send to a neighbour opens a link to it (D31). On by
    /// default; off where each handshake's airtime matters.
    pub fn set_open_links(&mut self, open: bool) {
        self.open_links = open;
    }

    /// Whether the node has a path to `to` on an open interface at `now`.
    #[must_use]
    pub fn knows_path(&self, to: &Destination, now: Millis) -> bool {
        self.router
            .path(to, now)
            .is_some_and(|path| self.interfaces.contains(&path.interface()))
    }

    /// Links held, open or opening.
    #[must_use]
    pub fn links(&self) -> usize {
        self.links.len()
    }

    /// Whether a link is still opening or has a message not yet
    /// acknowledged, so the node's timers may still send something a peer is
    /// waiting for. A simulator settles only once no node is busy (D37).
    #[must_use]
    pub fn links_busy(&self) -> bool {
        self.links.is_busy()
    }

    /// The round-trip time of an open link this node started to `peer`
    /// (D14, D31), while the link is on its destination's path (D86).
    #[must_use]
    pub fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality> {
        self.links.quality(peer, |to, route| {
            self.router
                .path(to, self.flushed_at)
                .is_some_and(|path| (path.interface(), path.next_hop()) == route)
        })
    }

    /// The largest payload a destination accepts (D29).
    #[must_use]
    pub const fn max_payload(&self) -> usize {
        SINGLE_PAYLOAD_MAX
    }

    /// Queues announces due by `now` and expires old paths. Call it when
    /// [`Engine::next_wake`] passes.
    pub fn tick(&mut self, now: Millis) {
        self.router.expire(now);
        self.receipts.expire(now);
        self.relay_links.expire(now);
        let produced = self.links.poll(micros(now));
        self.apply(produced);
        self.tick_holds(now);
        self.tick_ami_mode(now);
        if now < self.next_announce {
            return;
        }
        self.next_announce = now.saturating_add(ANNOUNCE_INTERVAL);
        let names = self.timed_names();
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        for name in names {
            self.announce_fresh(name, &interfaces, now);
        }
    }

    /// When the engine next has something to do: the next periodic announce,
    /// a link's next timer, or a relayed announce whose interface's budget
    /// will cover it (D39). Call [`Engine::tick`] and then take frames. A
    /// relay already due but whose interface had no room when frames were
    /// last taken is left to the driver, which takes frames again once the
    /// interface has room. A send or a received packet can bring this
    /// earlier, so read it again after each and after taking frames.
    #[must_use]
    pub fn next_wake(&self) -> Millis {
        let links = self
            .links
            .next_deadline_us()
            .map_or(u64::MAX, |us| us.div_ceil(1_000));
        // With nothing registered there is nothing to announce.
        let announce = if !self.has_timed_names() {
            u64::MAX
        } else {
            self.next_announce.0
        };
        let relays = self
            .router
            .next_relay_due(self.flushed_at)
            .map_or(u64::MAX, |due| due.0);
        // A receipt whose proof wait runs out is settled on the next tick.
        let receipts = self.receipts.next_expiry().map_or(u64::MAX, |at| at.0);
        // So is a hold that ends, and a held destination's path to ask for.
        let held = self.holds.next_wake().map_or(u64::MAX, |at| at.0);
        let ami = self.ami_mode_wake();
        Millis(
            announce
                .min(links)
                .min(relays)
                .min(receipts)
                .min(held)
                .min(ami),
        )
    }

    /// The next frame to send: the node's announces, then relayed announces
    /// within each interface's budget, then data by class.
    pub fn next_frame(&mut self, now: Millis) -> Option<(InterfaceId, Vec<u8>)> {
        self.next_frame_where(now, |_| true)
    }

    /// The next frame for an interface that is `ready` to take one, such as
    /// one whose driver queue has room. Frames for the others wait here.
    pub fn next_frame_where(
        &mut self,
        now: Millis,
        ready: impl Fn(InterfaceId) -> bool,
    ) -> Option<(InterfaceId, Vec<u8>)> {
        // A driver takes frames many times at one `now`; prune once.
        if self.flushed_at != now {
            self.router.drop_stale_relays(now);
        }
        self.flushed_at = now;
        // An announce waits until the driver has stored its time (D58). The
        // frames held count as taken at `now`, so no wake falls before it.
        if self.emission.to_store().is_some() {
            return None;
        }
        if let Some(frame) = self.outbound.pop_where(&ready) {
            // A single packet's proof wait starts as it leaves (D61).
            self.receipts.left(&frame.1, now);
            return Some(frame);
        }
        let interfaces: Vec<InterfaceId> = self
            .interfaces
            .iter()
            .copied()
            .filter(|interface| ready(*interface))
            .collect();
        interfaces
            .into_iter()
            .find_map(|interface| self.next_relayed_announce(interface, now))
    }

    /// Frames waiting to be sent.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.outbound.len()
    }

    /// The node's own announces dropped because too many were waiting.
    #[must_use]
    pub const fn announces_dropped(&self) -> u64 {
        self.announces_dropped
    }

    /// `interface`'s score: lowered by announces that fail verification
    /// (spec §8).
    pub fn interface_score(&mut self, interface: InterfaceId, now: Millis) -> Option<u32> {
        self.router.interface_score(interface, now)
    }

    /// Whether the node sends a delivery proof for each single packet it
    /// delivers (D47), which settles the sender's receipt (spec §12, D61).
    /// On by default; each proof costs a signature and a packet back.
    pub fn set_prove_deliveries(&mut self, prove: bool) {
        self.prove_deliveries = prove;
    }

    /// Single packets this node sent whose delivery proofs it awaits (D47).
    #[must_use]
    pub fn receipts_waiting(&self) -> usize {
        self.receipts.len()
    }

    /// Single packets this node sent whose delivery has been proven (D47).
    #[must_use]
    pub const fn deliveries_proven(&self) -> u64 {
        self.receipts.proven()
    }

    /// Destinations a transport node has passed on path requests for and
    /// waits to answer (D46).
    #[must_use]
    pub fn path_requests_waiting(&self) -> usize {
        self.path_waits.len()
    }

    /// The node's announces kept to answer path requests with: one for each
    /// destination on each open interface (D44).
    #[must_use]
    pub fn announces_kept(&self) -> usize {
        self.announced.len()
    }

    /// Packets remembered for duplicate suppression.
    #[must_use]
    pub fn seen(&self) -> usize {
        self.seen.len()
    }
}

/// `now` in the link table's microseconds.
const fn micros(now: Millis) -> u64 {
    now.0.saturating_mul(1_000)
}
