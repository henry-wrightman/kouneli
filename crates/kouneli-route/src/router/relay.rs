//! Where an announce leads: the path it sets, and its relay onto the open
//! interfaces (spec §8, decision register D21, D45). A browser's announce,
//! one that came first from the gateway, isn't relayed onto radios (spec
//! §7, D135). The radios get it once a copy arrives from elsewhere, so a
//! gateway client replaying others' announces first can't keep them off.

use std::sync::Arc;

use kouneli_types::InterfaceId;
use kouneli_types::limits::{MAX_HOPS, MTU};
use kouneli_wire::{CONTEXT_PATH_RESPONSE, VerifiedAnnounce};

use super::{AnnounceOutcome, Router};
use crate::outbound::Onto;
use crate::{Millis, Path};

impl Router {
    /// The path an outcome leads to, or `None` if the table doesn't change.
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
        let from_gateway = self.is_gateway(interface);
        match (outcome, current) {
            (AnnounceOutcome::New | AnnounceOutcome::Replaced, _) => Some(Path {
                hops,
                next_hop,
                interface,
                expires: now.saturating_add(self.config.path_expiry),
                random_hash: announce.random_hash(),
                radios_owed: from_gateway && self.relays_announces(announce),
            }),
            (AnnounceOutcome::Shortened, Some(current)) => Some(Path {
                hops,
                next_hop,
                interface,
                radios_owed: current.radios_owed && from_gateway,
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

    /// Relays onto radios what a browser's announce skipped there, when a
    /// copy of it arrives from outside the gateway while its path is live
    /// (D135): another node made or relayed it too, so it isn't the
    /// browser's alone. Once paid, the path owes nothing.
    pub(super) fn pay_radios(
        &mut self,
        announce: &VerifiedAnnounce<'_>,
        outcome: AnnounceOutcome,
        current: Option<Path>,
        arrival: InterfaceId,
        now: Millis,
    ) {
        let Some(path) = current else {
            return;
        };
        let copy = matches!(
            outcome,
            AnnounceOutcome::Duplicate | AnnounceOutcome::Shortened
        ) && path.random_hash == announce.random_hash();
        // A path response answers one requester, so it isn't a copy others
        // relay: it leaves the debt for the broadcast copy.
        let response = announce.context() == CONTEXT_PATH_RESPONSE;
        if !copy || response || !path.radios_owed || path.expires <= now {
            return;
        }
        if self.is_gateway(arrival) {
            return;
        }
        let destination = announce.destination();
        self.paths.insert(
            destination,
            Path {
                radios_owed: false,
                ..path
            },
        );
        // The copy kept to answer with, whose hops the path was set by: a
        // shorter copy's are no one's to pass on (D21, D45).
        if let Some(bytes) = self.answers.kept(&destination, path.random_hash) {
            let key = (destination, path.random_hash);
            self.relays
                .enqueue((arrival, Onto::Radios), key, &bytes, now);
        }
    }

    /// Whether `announce` is rebroadcast if it sets a path: by a transport
    /// node, unless it is a path response.
    fn relays_announces(&self, announce: &VerifiedAnnounce<'_>) -> bool {
        self.config.transport.is_some() && announce.context() != CONTEXT_PATH_RESPONSE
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
