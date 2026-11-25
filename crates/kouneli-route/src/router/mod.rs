//! Turning verified announces into routing state (spec §8).

mod counts;

use core::fmt;
use std::collections::BTreeSet;
use std::sync::Arc;

use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::{CONTEXT_PATH_RESPONSE, IdentityPublic, TransportId, VerifiedAnnounce};

use crate::admission::Admission;
use crate::answers::Answers;
use crate::lru::LruMap;
use crate::outbound::{Medium, Relays};
use crate::paths::{PathTable, Rank, decide};
use crate::seen::SeenAnnounces;
use crate::{ConfigError, Millis, Path, RouterConfig};

/// What an announce did to the routing state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnnounceOutcome {
    /// The first path to this destination.
    New,
    /// A later announce than the current path's, whatever its hops, so a
    /// destination that moved is followed (D83).
    Replaced,
    /// A copy of the current announce over a better route: fewer hops, or
    /// an interface that allows encryption where the current one doesn't
    /// (D74). The hops, next hop and interface move to it, but the expiry
    /// does not, so a replayed copy can't keep a path alive.
    Shortened,
    /// A copy of an announce already processed, or of the current path's
    /// announce. Nothing changed: a replay never refreshes or revives a path.
    Duplicate,
    /// A later announce on a lower-ranked interface than the live path's (D74).
    Kept,
    /// A valid announce made no later than the current path's (spec §8,
    /// invariant ROUTE-2): the path stays, whatever the hops, even if it has
    /// expired but not yet been removed.
    Stale,
    /// A valid announce that would have changed routing state, refused
    /// because its identity or interface is over its rate (spec §13).
    /// Nothing was recorded, so a later copy is not treated as a replay.
    RateLimited,
    /// The announce is past the hop limit (spec §8). Nothing was recorded.
    TooManyHops,
}

/// Routing state built from verified announces.
pub struct Router {
    config: RouterConfig,
    paths: PathTable,
    identities: LruMap<Destination, IdentityPublic>,
    seen: SeenAnnounces,
    admission: Admission,
    relays: Relays,
    answers: Answers,
    /// Interfaces that refuse encryption (spec §7, D65): paths on them rank
    /// below paths on others (D74). At most the interface limit.
    plain: BTreeSet<InterfaceId>,
}

impl Router {
    /// A router with these limits.
    ///
    /// # Errors
    ///
    /// A [`ConfigError`] if a limit is zero or above its hard cap.
    pub fn new(config: RouterConfig) -> Result<Self, ConfigError> {
        config.validate()?;
        Ok(Self {
            paths: PathTable::new(config.path_table_max),
            identities: LruMap::new(config.known_identities_max),
            seen: SeenAnnounces::new(config.announce_cache_max),
            admission: Admission::new(config.admission),
            relays: Relays::new(&config),
            answers: Answers::new(config.path_table_max),
            plain: BTreeSet::new(),
            config,
        })
    }

    /// Records what a verified announce, received on `interface` at `now`,
    /// says about its destination.
    ///
    /// A replay (an announce already seen, or the current path's own) never
    /// refreshes a path's expiry or brings back an expired or removed path;
    /// a replayed copy over fewer hops only moves the route. A new announce
    /// made no later than the current path's never replaces it (spec §8).
    /// A later one replaces the path whatever its hops, unless it arrived on
    /// an interface ranked below the live path's (D74, D83).
    pub fn on_announce(
        &mut self,
        announce: &VerifiedAnnounce<'_>,
        interface: InterfaceId,
        now: Millis,
    ) -> AnnounceOutcome {
        let hops = announce.hops();
        if hops > MAX_HOPS {
            return AnnounceOutcome::TooManyHops;
        }
        let destination = announce.destination();
        let random_hash = announce.random_hash();
        let seen = self.seen.contains(&(destination, random_hash));
        let current = self.paths.get(&destination).copied();
        let rank = current.map_or(Rank::Same, |path| self.rank(interface, path.interface));
        let outcome = decide(current.as_ref(), seen, random_hash, hops, rank, now);
        // Shortened copies are replays of the current announce, so they don't
        // spend the identity's budget: otherwise anyone could drain it.
        let charged = matches!(outcome, AnnounceOutcome::New | AnnounceOutcome::Replaced);
        let new_path = outcome == AnnounceOutcome::New;
        if charged
            && !self
                .admission
                .allow_change(announce.identity_hash(), interface, new_path, now)
        {
            return AnnounceOutcome::RateLimited;
        }
        self.identities
            .insert(destination, announce.identity(), now);
        // A kept announce changed nothing; its copy elsewhere still may (D83).
        if outcome != AnnounceOutcome::Kept {
            self.seen.insert((destination, random_hash));
        }
        let Some(path) = self.next_path(outcome, current, announce, interface, now) else {
            return outcome;
        };
        self.paths.insert(destination, path);
        self.relay(announce, interface, outcome, now);
        outcome
    }

    /// The path an outcome leads to, or `None` if the table doesn't change.
    fn next_path(
        &self,
        outcome: AnnounceOutcome,
        current: Option<Path>,
        announce: &VerifiedAnnounce<'_>,
        interface: InterfaceId,
        now: Millis,
    ) -> Option<Path> {
        let hops = announce.hops();
        let next_hop = announce.transport_id();
        match (outcome, current) {
            (AnnounceOutcome::New | AnnounceOutcome::Replaced, _) => Some(Path {
                hops,
                next_hop,
                interface,
                expires: now.saturating_add(self.config.path_expiry),
                random_hash: announce.random_hash(),
            }),
            (AnnounceOutcome::Shortened, Some(current)) => Some(Path {
                hops,
                next_hop,
                interface,
                ..current
            }),
            _ => None,
        }
    }

    /// Keeps the relayed copy of an announce that set a path, to answer
    /// path requests with (D45), and queues a fresh one for rebroadcast on
    /// the open interfaces, if this node is a transport node and the copy
    /// stays within the hop limit (spec §8, decision register D21). The
    /// context byte is copied as received (*observe*). A shorter copy of the
    /// current announce moves the path but is neither kept nor rebroadcast:
    /// its unsigned hop count is no one's to pass on, so answers keep the
    /// copy rebroadcast. A path response is kept but not rebroadcast, as it
    /// answers one requester (D44, *observe*).
    fn relay(
        &mut self,
        announce: &VerifiedAnnounce<'_>,
        arrival: InterfaceId,
        outcome: AnnounceOutcome,
        now: Millis,
    ) {
        let Some(transport_id) = self.config.transport else {
            return;
        };
        if outcome == AnnounceOutcome::Shortened {
            return;
        }
        let Some(packet) = announce.relay(transport_id) else {
            return;
        };
        // Can't fail to encode: MAX_PAYLOAD leaves room for the transport ID.
        let Some(bytes) = (packet.hops <= MAX_HOPS)
            .then(|| packet.encode(MTU).ok())
            .flatten()
        else {
            return;
        };
        let bytes: Arc<[u8]> = bytes.into();
        let key = (announce.destination(), announce.random_hash());
        self.answers.keep(key.0, key.1, &bytes, now);
        if announce.context() != CONTEXT_PATH_RESPONSE {
            self.relays.enqueue(arrival, key, &bytes, now);
        }
    }

    /// Queues an answer to a path request for `destination` that arrived on
    /// `interface`: the relayed copy of the announce its path came from,
    /// marked as a path response, within the interface's announce budget
    /// (D45). Only a transport node with a live path that doesn't leave by
    /// `interface` answers. Returns whether an answer, or a relay of the
    /// same announce that serves as one, is queued there.
    pub fn answer_path_request(
        &mut self,
        destination: &Destination,
        interface: InterfaceId,
        now: Millis,
    ) -> bool {
        let Some(path) = self.path(destination, now).copied() else {
            return false;
        };
        if path.interface == interface {
            return false;
        }
        let key = (*destination, path.random_hash);
        self.answers
            .response(destination, path.random_hash)
            .is_some_and(|bytes| self.relays.enqueue_on(interface, key, &bytes, now))
    }

    /// The path to `destination`, unless there is none or it has expired at
    /// `now`.
    #[must_use]
    pub fn path(&self, destination: &Destination, now: Millis) -> Option<&Path> {
        self.paths
            .get(destination)
            .filter(|path| path.expires > now)
    }

    /// The public keys behind `destination`, if an announce gave them.
    #[must_use]
    pub fn identity(&self, destination: &Destination) -> Option<IdentityPublic> {
        self.identities.get(destination).copied()
    }

    /// Takes one signature check from `interface`'s budget and the node's
    /// (spec §8). Call before verifying an announce; refuse the announce when
    /// this returns `false`.
    pub fn admit_for_verification(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.admission.admit_for_verification(interface, now)
    }

    /// Takes a signature check for a link or delivery proof that arrived on
    /// `interface`, from the proofs' own budgets (D62), so proofs passed back
    /// can't starve announce verification.
    pub fn admit_proof_verification(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.admission.admit_proof_verification(interface, now)
    }

    /// Takes a signature check for a proof or acknowledgement on one of the
    /// node's own links, from the interface's proofs budget and a node
    /// budget of its own (D63), so proofs passed back can't starve them.
    pub fn admit_own_link_verification(&mut self, interface: InterfaceId, now: Millis) -> bool {
        self.admission.admit_own_link_verification(interface, now)
    }

    /// Records an announce from `interface` that failed to parse or verify,
    /// lowering the interface's score (spec §8).
    pub fn report_bad_announce(&mut self, interface: InterfaceId, now: Millis) {
        self.admission.report_bad(interface, now);
    }

    /// `interface`'s score: how many more failed announces it has room for
    /// before it reaches the bottom. `None` for an untracked interface.
    pub fn interface_score(&mut self, interface: InterfaceId, now: Millis) -> Option<u32> {
        self.admission.score(interface, now)
    }

    /// Forgets `interface`'s admission state, freeing its slot. Call when the
    /// interface closes.
    pub fn remove_interface(&mut self, interface: InterfaceId) {
        self.admission.remove_interface(interface);
        self.relays.remove(interface);
        self.plain.remove(&interface);
    }

    /// Marks `interface` as one that refuses encryption, or allows it again
    /// (spec §7, D65). Paths on such an interface rank below paths on others,
    /// ahead of hops (D74). Returns `false`, changing nothing, when marking
    /// would pass the interface limit. `remove_interface` forgets the mark.
    pub fn set_encryption_allowed(&mut self, interface: InterfaceId, allowed: bool) -> bool {
        if allowed {
            self.plain.remove(&interface);
            return true;
        }
        if !self.plain.contains(&interface)
            && self.plain.len() >= self.config.admission.max_interfaces
        {
            return false;
        }
        self.plain.insert(interface);
        true
    }

    /// How an announce on `arrival` ranks against a path on `current`.
    fn rank(&self, arrival: InterfaceId, current: InterfaceId) -> Rank {
        match (self.plain.contains(&arrival), self.plain.contains(&current)) {
            (false, true) => Rank::Better,
            (true, false) => Rank::Worse,
            _ => Rank::Same,
        }
    }

    /// Opens `interface` for rebroadcasts, with its bitrate in bits per
    /// second and its kind of medium. Its announce budget is the configured
    /// share of that bitrate, starting empty. Returns `false` when the share
    /// comes to less than a byte per 8,000 seconds, or when the interface
    /// limit is reached. Opening an open interface updates its bitrate and
    /// medium but keeps its budget. Relay and admission state share the
    /// interface limit but are kept apart; `remove_interface` clears both.
    pub fn open_interface(
        &mut self,
        interface: InterfaceId,
        bitrate_bps: u64,
        medium: Medium,
        now: Millis,
    ) -> bool {
        self.relays.open(interface, bitrate_bps, medium, now)
    }

    /// The next relayed announce to send on `interface`, if one is queued,
    /// not stale, and the interface's announce budget allows it at `now`.
    /// Oldest first. Best effort: a relay the radio then refuses is lost.
    pub fn next_announce(&mut self, interface: InterfaceId, now: Millis) -> Option<Vec<u8>> {
        self.relays.next(interface, now)
    }

    /// The earliest time after `after` at which a relayed announce's
    /// interface budget covers it (D39). A driver that last asked for frames
    /// at `after` sleeps until then; a relay already covered waits only for
    /// its interface to have room.
    #[must_use]
    pub fn next_relay_due(&self, after: Millis) -> Option<Millis> {
        self.relays.next_due(after)
    }

    /// Drops relayed announces that have gone stale by `now` on every
    /// interface, including those with no room, so a relay held for a full
    /// interface can't outlive its age (D40).
    pub fn drop_stale_relays(&mut self, now: Millis) {
        self.relays.drop_stale(now);
    }

    /// Whether a relayed announce's interface budget already covered it at
    /// `at` (D40). A driver that took every frame it could at `at` and still
    /// has one is holding it for an interface with no room.
    #[must_use]
    pub fn relay_covered(&self, at: Millis) -> bool {
        self.relays.any_covered(at)
    }

    /// This node's transport ID, if it is a transport node.
    #[must_use]
    pub const fn transport(&self) -> Option<TransportId> {
        self.config.transport
    }

    /// Makes this node a transport node with `transport` as its ID, or an
    /// end node with `None`, while it runs (spec §14, D73). An end node
    /// drops the announces queued for rebroadcast. Paths, and the copies kept
    /// to answer path requests with, stay; they expire as usual.
    pub fn set_transport(&mut self, transport: Option<TransportId>) {
        self.config.transport = transport;
        if transport.is_none() {
            self.relays.clear();
        }
    }

    /// Relayed announces waiting on `interface`.
    #[must_use]
    pub fn queued_announces(&self, interface: InterfaceId) -> usize {
        self.relays.queued(interface)
    }

    /// Removes paths that have expired at `now`, returning how many.
    pub fn expire(&mut self, now: Millis) -> usize {
        self.paths.remove_expired(now)
    }
}

/// Counts only: the tables hold keys and topology that don't belong in logs.
impl fmt::Debug for Router {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("paths", &self.paths.len())
            .field("identities", &self.identities.len())
            .field("seen", &self.seen.len())
            .field("interfaces", &self.admission.interface_count())
            .field("rate_limits", &self.admission.rate_limit_count())
            .finish_non_exhaustive()
    }
}
