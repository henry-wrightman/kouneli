//! Announce admission (spec §8, §13).
//!
//! Before verification: each interface and the node as a whole have a budget
//! of signature checks, and an interface that keeps sending announces that
//! fail is muted until its score recovers. That state is keyed only by
//! interface, never by anything inside an announce (§8).
//!
//! After verification: each destination may change routing state only so
//! often, and each interface may introduce only so many new destinations, so
//! a flood can't push honest paths out of a full table (decision register
//! D20). That state changes only for verified announces (ROUTE-1).

use std::collections::BTreeMap;

use ami_types::limits::{INTERFACES_MAX, RATE_LIMIT_ENTRIES_MAX};
use ami_types::{Destination, InterfaceId};

use crate::bucket::TokenBucket;
use crate::lru::LruMap;
use crate::{ConfigError, Millis, Rate};

const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;

/// Admission limits. Every value is *provisional*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionConfig {
    /// Interfaces tracked, at most [`INTERFACES_MAX`]. Others are refused.
    pub max_interfaces: usize,
    /// Signature checks per interface.
    pub verify_per_interface: Rate,
    /// Signature checks for the whole node.
    pub verify_node: Rate,
    /// Failed announces an interface may send before it is muted.
    pub bad_announces_per_interface: Rate,
    /// Routing changes per destination.
    pub announces_per_destination: Rate,
    /// New destinations per interface.
    pub new_paths_per_interface: Rate,
    /// Destinations with rate-limit state, at most [`RATE_LIMIT_ENTRIES_MAX`].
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
            announces_per_destination: rate(1, MINUTE, 5),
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
            && self.announces_per_destination.is_valid()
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
    bad: TokenBucket,
    new_paths: TokenBucket,
}

#[derive(Debug)]
pub(crate) struct Admission {
    config: AdmissionConfig,
    node: TokenBucket,
    interfaces: BTreeMap<InterfaceId, InterfaceState>,
    destinations: LruMap<Destination, TokenBucket>,
}

impl Admission {
    pub(crate) fn new(config: AdmissionConfig) -> Self {
        Self {
            node: TokenBucket::full(&config.verify_node, Millis(0)),
            interfaces: BTreeMap::new(),
            destinations: LruMap::new(config.rate_limit_entries_max),
            config,
        }
    }

    pub(crate) fn interface_count(&self) -> usize {
        self.interfaces.len()
    }

    pub(crate) fn rate_limit_count(&self) -> usize {
        self.destinations.len()
    }

    /// Takes a signature check from the interface's and the node's budgets,
    /// or neither. Refused while the interface is muted or untracked.
    pub(crate) fn admit_for_verification(&mut self, id: InterfaceId, now: Millis) -> bool {
        let config = self.config;
        let node_has = self.node.has(&config.verify_node, now);
        let Some(state) = interface(&mut self.interfaces, &config, id, now) else {
            return false;
        };
        if !state.bad.has(&config.bad_announces_per_interface, now)
            || !node_has
            || !state.verify.take(&config.verify_per_interface, now)
        {
            return false;
        }
        self.node.take(&config.verify_node, now)
    }

    /// Records an announce from `id` that failed to parse or verify.
    pub(crate) fn report_bad(&mut self, id: InterfaceId, now: Millis) {
        let config = self.config;
        if let Some(state) = interface(&mut self.interfaces, &config, id, now) {
            state.bad.take(&config.bad_announces_per_interface, now);
        }
    }

    /// Whether a verified announce may change routing state for
    /// `destination`, taking from the destination's budget and, for a new
    /// destination, the interface's. Takes from both or neither.
    pub(crate) fn allow_change(
        &mut self,
        destination: Destination,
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
        let rate = config.announces_per_destination;
        if self.destinations.get(&destination).is_none() {
            self.destinations
                .insert(destination, TokenBucket::full(&rate, now), now);
        }
        let Some(bucket) = self.destinations.get_mut(destination, now) else {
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
        bad: TokenBucket::full(&config.bad_announces_per_interface, now),
        new_paths: TokenBucket::full(&config.new_paths_per_interface, now),
    }))
}
