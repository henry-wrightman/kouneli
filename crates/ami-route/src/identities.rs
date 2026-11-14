//! Known identities: the public keys behind each destination, so the node can
//! encrypt to it. Bounded, evicting the least recently announced.

use std::collections::{BTreeMap, BTreeSet};

use ami_types::Destination;
use ami_wire::IdentityPublic;

use crate::Millis;

#[derive(Debug)]
pub(crate) struct KnownIdentities {
    keys: BTreeMap<Destination, (IdentityPublic, Millis)>,
    order: BTreeSet<(Millis, Destination)>,
    max: usize,
}

impl KnownIdentities {
    pub(crate) const fn new(max: usize) -> Self {
        Self {
            keys: BTreeMap::new(),
            order: BTreeSet::new(),
            max,
        }
    }

    pub(crate) fn get(&self, destination: &Destination) -> Option<IdentityPublic> {
        self.keys.get(destination).map(|(identity, _)| *identity)
    }

    pub(crate) fn len(&self) -> usize {
        self.keys.len()
    }

    /// Records the keys a verified announce gave for `destination`, as seen
    /// at `now`. The binding check makes them the only keys that destination
    /// can have, so a later announce only refreshes the time.
    pub(crate) fn record(
        &mut self,
        destination: Destination,
        identity: IdentityPublic,
        now: Millis,
    ) {
        if let Some((_, seen)) = self.keys.remove(&destination) {
            self.order.remove(&(seen, destination));
        } else if self.keys.len() >= self.max
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.keys.remove(&oldest);
        }
        self.order.insert((now, destination));
        self.keys.insert(destination, (identity, now));
    }
}
