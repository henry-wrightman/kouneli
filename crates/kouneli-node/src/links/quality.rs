//! How a link this node opened is doing, for `link_quality` (§12).

use kouneli_types::{Destination, IdentityHash, InterfaceId, LinkQuality};
use kouneli_wire::TransportId;

use super::Links;

impl Links {
    /// The round-trip time of the open link this node started to `peer`,
    /// if `on_path` says the link is on its destination's path: a link left
    /// on a route the path moved off measures that route, not the one
    /// messages take (D86).
    pub(crate) fn quality(
        &self,
        peer: &IdentityHash,
        on_path: impl Fn(&Destination, (InterfaceId, Option<TransportId>)) -> bool,
    ) -> Option<LinkQuality> {
        self.opened.values().find_map(|id| {
            let info = self.info.get(&id.destination())?;
            let route = (info.interface, info.next_hop);
            if info.peer.as_ref() != Some(peer) || !on_path(&info.destination, route) {
                return None;
            }
            let rtt = self.table.link(*id)?.rtt_us()?;
            Some(LinkQuality::from_rtt(0, rtt))
        })
    }
}
