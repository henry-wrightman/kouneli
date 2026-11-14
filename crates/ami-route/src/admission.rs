//! Announce admission (spec §8, §13).
//!
//! Before verification: each interface and the node as a whole have a budget
//! of signature checks, taken together or not at all. That state is keyed only
//! by interface, never by anything inside an announce (§8). Announces that
//! fail lower the interface's score. The score is recorded, not used to mute
//! the interface: on a shared medium that would let anyone silence it cheaply.
//!
//! After verification: each identity may change routing state only so often
//! (§13), and each interface may introduce only so many new destinations.
//! That slows a flood's displacement of honest paths from a full table, but
//! doesn't prevent it (decision register D20). This state changes only for
//! verified announces (ROUTE-1).

use std::collections::BTreeMap;

use ami_types::limits::{INTERFACES_MAX, RATE_LIMIT_ENTRIES_MAX};
use ami_types::{IdentityHash, InterfaceId};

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
    /// How fast an interface's score recovers from failed announces, and the
    /// most it holds.
    pub bad_announces_per_interface: Rate,
    /// Routing changes per identity, across all its destinations.
    pub announces_per_identity: Rate,
    /// New destinations per interface.
    pub new_paths_per_interface: Rate,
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
            bad_announces_per_interface: rate(10, MINUTE, 20),
            announces_per_identity: rate(1, MINUTE, 5),
            new_paths_per_interface: rate(30, MINUTE, 60),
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
            && self.bad_announces_per_interface.is_valid()
            && self.announces_per_identity.is_valid()
            && self.new_paths_per_interface.is_valid();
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

#[derive(Debug)]
struct InterfaceState {
    verify: TokenBucket,
    score: TokenBucket,
    new_paths: TokenBucket,
}

#[derive(Debug)]
pub(crate) struct Admission {
    config: AdmissionConfig,
    node: TokenBucket,
    interfaces: BTreeMap<InterfaceId, InterfaceState>,
    identities: LruMap<IdentityHash, TokenBucket>,
}

impl Admission {
    pub(crate) fn new(config: AdmissionConfig) -> Self {
        Self {
            node: TokenBucket::full(&config.verify_node, Millis(0)),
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

    /// Takes a signature check from the interface's budget and the node's,
    /// or from neither. Refused for an untracked interface past the limit.
    pub(crate) fn admit_for_verification(&mut self, id: InterfaceId, now: Millis) -> bool {
        let config = self.config;
        let node_has = self.node.has(&config.verify_node, now);
        let Some(state) = interface(&mut self.interfaces, &config, id, now) else {
            return false;
        };
        if !node_has || !state.verify.has(&config.verify_per_interface, now) {
            return false;
        }
        state.verify.take(&config.verify_per_interface, now)
            && self.node.take(&config.verify_node, now)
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
    /// identity's budget and, for a new destination, the interface's. Takes
    /// from both or neither.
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
        !new_path || state.new_paths.take(&config.new_paths_per_interface, now)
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
        score: TokenBucket::full(&config.bad_announces_per_interface, now),
        new_paths: TokenBucket::full(&config.new_paths_per_interface, now),
    }))
}
