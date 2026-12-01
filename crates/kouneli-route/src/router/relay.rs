//! Where an announce leads: the path it sets, and its relay onto the open
//! interfaces (spec §8, decision register D21, D45). A browser's announce,
//! one that came first from the gateway, isn't relayed onto radios (spec
//! §7, D135). A path response or a copy at the hop limit isn't relayed at
//! all (D44). Hops and context aren't signed, so anyone could send such a
//! copy first: the path then owes the relay it skipped, paid by the first
//! broadcast copy from elsewhere (D135, D136).

use std::sync::Arc;

use kouneli_types::InterfaceId;
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_wire::{CONTEXT_PATH_RESPONSE, VerifiedAnnounce};

use super::{AnnounceOutcome, Router};
use crate::outbound::Onto;
use crate::paths::Owed;
use crate::{Millis, Path};

impl Router {
    /// The path an outcome leads to, or `None` if the table doesn't change.
    /// `current` is the path as it stands after [`Router::pay_owed`].
    pub(super) fn next_path(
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
                owed: self.owed(announce, interface),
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
    /// answers one requester (D44, *observe*). A browser's announce skips
    /// radios (D135).
    pub(super) fn relay(
        &mut self,
        announce: &VerifiedAnnounce<'_>,
        arrival: InterfaceId,
        outcome: AnnounceOutcome,
        now: Millis,
    ) {
        if outcome == AnnounceOutcome::Shortened {
            return;
        }
        let Some(bytes) = self.relayed(announce) else {
            return;
        };
        let key = (announce.destination(), announce.random_hash());
        self.answers.keep(key.0, key.1, &bytes, now);
        if announce.context() != CONTEXT_PATH_RESPONSE {
            let onto = if self.is_gateway(arrival) {
                Onto::NotRadios
            } else {
                Onto::All
            };
            self.relays.enqueue((arrival, onto), key, &bytes, now);
        }
    }

    /// Pays what the current path's announce is owed, when a broadcast copy
    /// of it arrives while the path is live (D135, D136), and returns the
    /// path as it then stands. A copy from the gateway pays all but radios.
    /// An end node pays nothing: it relays nothing (D21).
    pub(super) fn pay_owed(
        &mut self,
        announce: &VerifiedAnnounce<'_>,
        outcome: AnnounceOutcome,
        current: Option<Path>,
        arrival: InterfaceId,
        now: Millis,
    ) -> Option<Path> {
        let path = current?;
        let copy = matches!(
            outcome,
            AnnounceOutcome::Duplicate | AnnounceOutcome::Shortened
        ) && path.random_hash == announce.random_hash();
        // A path response answers one requester, so it pays nothing.
        let broadcast = announce.context() != CONTEXT_PATH_RESPONSE;
        let relaying = self.config.transport.is_some();
        if !copy || !broadcast || !relaying || path.expires <= now {
            return current;
        }
        let (onto, left) = match (path.owed, self.is_gateway(arrival)) {
            (Owed::Nothing, _) | (Owed::Radios, true) => return current,
            (Owed::Radios, false) => (Onto::Radios, Owed::Nothing),
            (Owed::Everywhere, true) => (Onto::NotRadios, Owed::Radios),
            (Owed::Everywhere, false) => (Onto::All, Owed::Nothing),
        };
        let Some(bytes) = self.owed_copy(announce, path, now) else {
            return current;
        };
        let destination = announce.destination();
        let key = (destination, path.random_hash);
        self.relays.enqueue((arrival, onto), key, &bytes, now);
        let paid = Path { owed: left, ..path };
        self.paths.insert(destination, paid);
        Some(paid)
    }

    /// The copy that pays what `path` is owed. Radios get the copy the
    /// others got, kept to answer with (D45). Where nothing was relayed, or
    /// that copy is no longer kept, `announce`'s relayed copy is, and is kept
    /// in turn: it is what would have been relayed had it come first.
    fn owed_copy(
        &mut self,
        announce: &VerifiedAnnounce<'_>,
        path: Path,
        now: Millis,
    ) -> Option<Arc<[u8]>> {
        let destination = announce.destination();
        if path.owed == Owed::Radios
            && let Some(bytes) = self.answers.kept(&destination, path.random_hash)
        {
            return Some(bytes);
        }
        let bytes = self.relayed(announce)?;
        self.answers
            .keep(destination, path.random_hash, &bytes, now);
        Some(bytes)
    }

    /// Where a path set by `announce` is owed a relay: nowhere on a node
    /// that doesn't relay; everywhere if this copy isn't relayed, being a
    /// path response or at the hop limit; radios if a browser's.
    fn owed(&self, announce: &VerifiedAnnounce<'_>, arrival: InterfaceId) -> Owed {
        if self.config.transport.is_none() {
            Owed::Nothing
        } else if announce.context() == CONTEXT_PATH_RESPONSE || announce.hops() >= MAX_HOPS {
            Owed::Everywhere
        } else if self.is_gateway(arrival) {
            Owed::Radios
        } else {
            Owed::Nothing
        }
    }

    /// The copy of `announce` this node relays, if it is a transport node
    /// and the copy stays within the hop limit.
    fn relayed(&self, announce: &VerifiedAnnounce<'_>) -> Option<Arc<[u8]>> {
        let packet = announce.relay(self.config.transport?)?;
        // Can't fail to encode: MAX_PAYLOAD leaves room for the transport ID.
        let bytes = (packet.hops <= MAX_HOPS)
            .then(|| packet.encode(MTU).ok())
            .flatten()?;
        Some(bytes.into())
    }
}
