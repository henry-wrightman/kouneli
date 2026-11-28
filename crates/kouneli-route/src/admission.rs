//! Announce admission (spec §8, §13).
//!
//! Before verification: each interface and the node as a whole have a budget
//! of signature checks, taken together or not at all. That state is keyed only
//! by interface, never by anything inside an announce (§8). Link and delivery
//! proofs have budgets of their own, alike in shape, so a relay passing many
//! proofs back can't spend what its announces need (decision register D62).
//! The browser gateway's interfaces also share a budget of each kind, so a
//! crowd of browsers can't take what the node's peers need (ADR 0014, D117).
//! Announces that fail lower the interface's score. The score is recorded,
//! not used to mute the interface: on a shared medium that would let anyone
//! silence it cheaply.
//!
//! After verification: each identity may change routing state only so often
//! (§13), and each interface may introduce only so many new destinations,
//! the gateway's interfaces only so many between them.
//! That slows a flood's displacement of honest paths from a full table, but
//! doesn't prevent it (decision register D20). This state changes only for
//! verified announces (ROUTE-1).

use std::collections::BTreeMap;

use kouneli_types::limits::{INTERFACES_MAX, RATE_LIMIT_ENTRIES_MAX};
use kouneli_types::{IdentityHash, InterfaceId};

use crate::bucket::TokenBucket;
use crate::lru::LruMap;
use crate::{ConfigError, Millis, Rate};

const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;

/// Admission limits. Every value is *provisional*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionConfig {
    /// Interfaces tracked, at most [`INTERFACES_MAX`]. Others are refused
    /// until one is removed.
    pub max_interfaces: usize,
    /// Signature checks per interface.
    pub verify_per_interface: Rate,
    /// Signature checks for the whole node.
    pub verify_node: Rate,
    /// Signature checks of link and delivery proofs per interface (D62).
    pub verify_proofs_per_interface: Rate,
    /// Signature checks of proofs for the whole node (D62).
    pub verify_proofs_node: Rate,
    /// Signature checks on the node's own links for the whole node: the
    /// proof answering a link it started, and acknowledgements (D63).
    pub verify_own_links_node: Rate,
    /// How fast an interface's score recovers from failed announces, and the
    /// most it holds.
    pub bad_announces_per_interface: Rate,
    /// Routing changes per identity, across all its destinations.
    pub announces_per_identity: Rate,
    /// New destinations per interface.
    pub new_paths_per_interface: Rate,
    /// Signature checks shared by the browser gateway's interfaces, besides
    /// each one's own (ADR 0014, D117).
    pub verify_gateway: Rate,
    /// Proof signature checks shared by the gateway's interfaces (D117).
    pub verify_proofs_gateway: Rate,
    /// Signature checks on the node's own links shared by the gateway's
    /// interfaces, apart from the proofs' as for the node (D63, D117).
    pub verify_own_links_gateway: Rate,
    /// New destinations shared by the gateway's interfaces (D117).
    pub new_paths_gateway: Rate,
    /// Identities with rate-limit state, at most [`RATE_LIMIT_ENTRIES_MAX`].
    pub rate_limit_entries_max: usize,
}

impl Default for AdmissionConfig {
    fn default() -> Self {
        let rate = |count, per, burst| Rate {
            count,
            per: Millis(per),
            burst,
        };
        Self {
            max_interfaces: 64,
            verify_per_interface: rate(20, SECOND, 40),
            verify_node: rate(100, SECOND, 200),
            // An interface's inbound packets a second (D30), which every
            // proof passes first.
            verify_proofs_per_interface: rate(100, SECOND, 100),
            verify_proofs_node: rate(400, SECOND, 400),
            // Four interfaces' worth, as for proofs, so one can't take it all.
            verify_own_links_node: rate(400, SECOND, 400),
            bad_announces_per_interface: rate(10, MINUTE, 20),
            announces_per_identity: rate(1, MINUTE, 5),
            new_paths_per_interface: rate(30, MINUTE, 60),
            // Two peers' worth for every browser together (D117).
            verify_gateway: rate(40, SECOND, 80),
            verify_proofs_gateway: rate(200, SECOND, 200),
            verify_own_links_gateway: rate(200, SECOND, 200),
            new_paths_gateway: rate(60, MINUTE, 120),
            rate_limit_entries_max: RATE_LIMIT_ENTRIES_MAX,
        }
    }
}

impl AdmissionConfig {
    /// Checks every rate and limit.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Zero`] or [`ConfigError::AboveHardCap`].
    pub const fn validate(&self) -> Result<(), ConfigError> {
        let rates_valid = self.verify_per_interface.is_valid()
            && self.verify_node.is_valid()
            && self.verify_proofs_per_interface.is_valid()
            && self.verify_proofs_node.is_valid()
            && self.verify_own_links_node.is_valid()
            && self.bad_announces_per_interface.is_valid()
            && self.announces_per_identity.is_valid()
            && self.new_paths_per_interface.is_valid()
            && self.verify_gateway.is_valid()
            && self.verify_proofs_gateway.is_valid()
            && self.verify_own_links_gateway.is_valid()
            && self.new_paths_gateway.is_valid();
        if !rates_valid || self.max_interfaces == 0 || self.rate_limit_entries_max == 0 {
            return Err(ConfigError::Zero);
        }
        if self.max_interfaces > INTERFACES_MAX
            || self.rate_limit_entries_max > RATE_LIMIT_ENTRIES_MAX
        {
            return Err(ConfigError::AboveHardCap);
        }
        Ok(())
    }
}

/// Which signature budget a check draws on.
#[derive(Clone, Copy, Debug)]
enum Check {
    Announce,
    Proof,
    /// A check on one of the node's own links: the interface's proofs budget,
    /// and a node budget of its own (D63).
    OwnLink,
}

#[derive(Debug)]
struct InterfaceState {
    verify: TokenBucket,
    verify_proofs: TokenBucket,
    score: TokenBucket,
    new_paths: TokenBucket,
    /// Whether it is one of the browser gateway's (D117).
    gateway: bool,
}

/// What the browser gateway's interfaces share (D117).
#[derive(Debug)]
struct Gateway {
    verify: TokenBucket,
    verify_proofs: TokenBucket,
    own_links: TokenBucket,
    new_paths: TokenBucket,
}

#[derive(Debug)]
pub(crate) struct Admission {
    config: AdmissionConfig,
    node: TokenBucket,
    proofs_node: TokenBucket,
    own_links_node: TokenBucket,
    gateway: Gateway,
    interfaces: BTreeMap<InterfaceId, InterfaceState>,
    identities: LruMap<IdentityHash, TokenBucket>,
}

impl Admission {
    pub(crate) fn new(config: AdmissionConfig) -> Self {
        Self {
            node: TokenBucket::full(&config.verify_node, Millis(0)),
            proofs_node: TokenBucket::full(&config.verify_proofs_node, Millis(0)),
            own_links_node: TokenBucket::full(&config.verify_own_links_node, Millis(0)),
            gateway: Gateway {
                verify: TokenBucket::full(&config.verify_gateway, Millis(0)),
                verify_proofs: TokenBucket::full(&config.verify_proofs_gateway, Millis(0)),
                own_links: TokenBucket::full(&config.verify_own_links_gateway, Millis(0)),
                new_paths: TokenBucket::full(&config.new_paths_gateway, Millis(0)),
            },
            interfaces: BTreeMap::new(),
            identities: LruMap::new(config.rate_limit_entries_max),
            config,
        }
    }

    pub(crate) fn interface_count(&self) -> usize {
        self.interfaces.len()
    }

    pub(crate) fn rate_limit_count(&self) -> usize {
        self.identities.len()
    }

    pub(crate) fn remove_interface(&mut self, id: InterfaceId) {
        self.interfaces.remove(&id);
    }

    /// Makes `id` one of the browser gateway's, sharing its budgets until
    /// removed (D117). False, changing nothing, past the interface limit.
    pub(crate) fn mark_gateway(&mut self, id: InterfaceId, now: Millis) -> bool {
        let config = self.config;
        interface(&mut self.interfaces, &config, id, now)
            .map(|state| state.gateway = true)
            .is_some()
    }

    /// Whether `id` is one of the browser gateway's.
    pub(crate) fn is_gateway(&self, id: InterfaceId) -> bool {
        self.interfaces.get(&id).is_some_and(|state| state.gateway)
    }

    /// Takes an announce's signature check from the interface's budget and
    /// the node's, and the gateway's for one of its interfaces, or from
    /// none. Refused for an untracked interface past the limit.
    pub(crate) fn admit_for_verification(&mut self, id: InterfaceId, now: Millis) -> bool {
        self.admit(id, now, Check::Announce)
    }

    /// As [`Admission::admit_for_verification`], for a proof's signature,
    /// from the proofs' budgets (D62).
    pub(crate) fn admit_proof_verification(&mut self, id: InterfaceId, now: Millis) -> bool {
        self.admit(id, now, Check::Proof)
    }

    /// As [`Admission::admit_proof_verification`], for a signature on one of
    /// the node's own links: the interface's proofs budget, and the own
    /// links' node budget, so proofs passed back can't starve them (D63).
    pub(crate) fn admit_own_link_verification(&mut self, id: InterfaceId, now: Millis) -> bool {
        self.admit(id, now, Check::OwnLink)
    }

    fn admit(&mut self, id: InterfaceId, now: Millis, check: Check) -> bool {
        let config = self.config;
        let (per_interface, per_node, node) = match check {
            Check::Announce => (
                config.verify_per_interface,
                config.verify_node,
                &mut self.node,
            ),
            Check::Proof => (
                config.verify_proofs_per_interface,
                config.verify_proofs_node,
                &mut self.proofs_node,
            ),
            Check::OwnLink => (
                config.verify_proofs_per_interface,
                config.verify_own_links_node,
                &mut self.own_links_node,
            ),
        };
        let (shared, gateway) = match check {
            Check::Announce => (config.verify_gateway, &mut self.gateway.verify),
            Check::Proof => (
                config.verify_proofs_gateway,
                &mut self.gateway.verify_proofs,
            ),
            Check::OwnLink => (config.verify_own_links_gateway, &mut self.gateway.own_links),
        };
        let node_has = node.has(&per_node, now);
        let Some(state) = interface(&mut self.interfaces, &config, id, now) else {
            return false;
        };
        let pooled = state.gateway;
        let bucket = match check {
            Check::Announce => &mut state.verify,
            Check::Proof | Check::OwnLink => &mut state.verify_proofs,
        };
        let gateway_has = !pooled || gateway.has(&shared, now);
        if !node_has || !gateway_has || !bucket.has(&per_interface, now) {
            return false;
        }
        bucket.take(&per_interface, now)
            && node.take(&per_node, now)
            && (!pooled || gateway.take(&shared, now))
    }

    /// Lowers `id`'s score for an announce that failed to parse or verify.
    pub(crate) fn report_bad(&mut self, id: InterfaceId, now: Millis) {
        let config = self.config;
        if let Some(state) = interface(&mut self.interfaces, &config, id, now) {
            state.score.take(&config.bad_announces_per_interface, now);
        }
    }

    /// `id`'s score at `now`: how many more failed announces it has room for.
    pub(crate) fn score(&mut self, id: InterfaceId, now: Millis) -> Option<u32> {
        let rate = self.config.bad_announces_per_interface;
        self.interfaces
            .get_mut(&id)
            .map(|state| state.score.tokens(&rate, now))
    }

    /// Whether a verified announce may change routing state, taking from the
    /// identity's budget and, for a new destination, the interface's and,
    /// for one of the gateway's interfaces, the gateway's. Takes from all or
    /// none.
    pub(crate) fn allow_change(
        &mut self,
        identity: IdentityHash,
        id: InterfaceId,
        new_path: bool,
        now: Millis,
    ) -> bool {
        let config = self.config;
        let Some(state) = interface(&mut self.interfaces, &config, id, now) else {
            return false;
        };
        if new_path && !state.new_paths.has(&config.new_paths_per_interface, now) {
            return false;
        }
        let pooled = new_path && state.gateway;
        let shared = config.new_paths_gateway;
        if pooled && !self.gateway.new_paths.has(&shared, now) {
            return false;
        }
        let rate = config.announces_per_identity;
        if self.identities.get(&identity).is_none() {
            self.identities
                .insert(identity, TokenBucket::full(&rate, now), now);
        }
        let Some(bucket) = self.identities.get_mut(identity, now) else {
            return false;
        };
        if !bucket.take(&rate, now) {
            return false;
        }
        let own = !new_path || state.new_paths.take(&config.new_paths_per_interface, now);
        own && (!pooled || self.gateway.new_paths.take(&shared, now))
    }
}

/// The state for `id`, created if there is room.
fn interface<'a>(
    interfaces: &'a mut BTreeMap<InterfaceId, InterfaceState>,
    config: &AdmissionConfig,
    id: InterfaceId,
    now: Millis,
) -> Option<&'a mut InterfaceState> {
    if !interfaces.contains_key(&id) && interfaces.len() >= config.max_interfaces {
        return None;
    }
    Some(interfaces.entry(id).or_insert_with(|| InterfaceState {
        verify: TokenBucket::full(&config.verify_per_interface, now),
        verify_proofs: TokenBucket::full(&config.verify_proofs_per_interface, now),
        score: TokenBucket::full(&config.bad_announces_per_interface, now),
        new_paths: TokenBucket::full(&config.new_paths_per_interface, now),
        gateway: false,
    }))
}
