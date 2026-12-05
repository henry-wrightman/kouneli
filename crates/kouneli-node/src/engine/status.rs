//! What the node engine reports about itself: paths, links, queues,
//! receipts and caches.

use kouneli_route::Millis;
use kouneli_types::{Destination, IdentityHash, InterfaceId, LinkQuality};

use super::Engine;

impl Engine {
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

    /// Chunked transfers this node is sending or will send (D137).
    #[must_use]
    pub const fn transfers_sending(&self) -> usize {
        self.transfers.len()
    }

    /// Chunked transfers arriving on links this node answered, not yet
    /// whole (D137).
    #[must_use]
    pub fn transfers_receiving(&self) -> usize {
        self.links.transfers_receiving()
    }

    /// Packets remembered for duplicate suppression.
    #[must_use]
    pub fn seen(&self) -> usize {
        self.seen.len()
    }
}
