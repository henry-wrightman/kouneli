//! Turning verified announces into routing state (spec §8).

use ami_types::limits::MAX_HOPS;
use ami_types::{Destination, InterfaceId};
use ami_wire::{IdentityPublic, VerifiedAnnounce};

use crate::identities::KnownIdentities;
use crate::paths::PathTable;
use crate::seen::SeenAnnounces;
use crate::{ConfigError, Millis, Path, RouterConfig};

/// What an announce did to the routing state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnnounceOutcome {
    /// The first path to this destination.
    New,
    /// A better, newer or replacement path: fewer hops, a fresh announce at
    /// equal hops, or the old path had expired.
    Replaced,
    /// A copy of an announce already processed. Nothing changed.
    Duplicate,
    /// A valid announce over a longer path than the current one, which stays.
    Kept,
    /// The announce reached the hop limit (spec §8). Nothing was recorded.
    TooManyHops,
}

/// Routing state built from verified announces.
#[derive(Debug)]
pub struct Router {
    config: RouterConfig,
    paths: PathTable,
    identities: KnownIdentities,
    seen: SeenAnnounces,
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
            identities: KnownIdentities::new(config.known_identities_max),
            seen: SeenAnnounces::new(config.announce_cache_max),
            config,
        })
    }

    /// Records what a verified announce, received on `interface` at `now`,
    /// says about its destination.
    ///
    /// Which of two announces is *older* (spec §8) can't be told yet: that
    /// waits for the interop rig to observe the random hash's layout. Until
    /// then a valid announce replaces the path when it has fewer hops, when it
    /// is new and has equal hops, or when the current path has expired.
    pub fn on_announce(
        &mut self,
        announce: &VerifiedAnnounce<'_>,
        interface: InterfaceId,
        now: Millis,
    ) -> AnnounceOutcome {
        let hops = announce.hops();
        if hops >= MAX_HOPS {
            return AnnounceOutcome::TooManyHops;
        }
        let destination = announce.destination();
        self.identities
            .record(destination, announce.identity(), now);
        let random_hash = announce.random_hash();
        let seen = self.seen.check_and_insert((destination, random_hash));
        let outcome = match self.paths.get(&destination) {
            None => AnnounceOutcome::New,
            Some(current) if current.expires <= now || hops < current.hops => {
                AnnounceOutcome::Replaced
            }
            Some(_) if seen => AnnounceOutcome::Duplicate,
            Some(current) if hops == current.hops => AnnounceOutcome::Replaced,
            Some(_) => AnnounceOutcome::Kept,
        };
        if matches!(outcome, AnnounceOutcome::New | AnnounceOutcome::Replaced) {
            let path = Path {
                hops,
                next_hop: announce.transport_id(),
                interface,
                expires: now.saturating_add(self.config.path_expiry),
                random_hash,
            };
            self.paths.insert(destination, path);
        }
        outcome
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
        self.identities.get(destination)
    }

    /// Removes paths that have expired at `now`, returning how many.
    pub fn expire(&mut self, now: Millis) -> usize {
        self.paths.remove_expired(now)
    }

    /// Paths held.
    #[must_use]
    pub fn path_count(&self) -> usize {
        self.paths.len()
    }

    /// Destinations whose keys are known.
    #[must_use]
    pub fn identity_count(&self) -> usize {
        self.identities.len()
    }

    /// Announces remembered for duplicate suppression.
    #[must_use]
    pub fn seen_count(&self) -> usize {
        self.seen.len()
    }
}
