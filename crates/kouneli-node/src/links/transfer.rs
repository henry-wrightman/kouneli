//! What a transfer's sender needs of the link it goes on (D137): where the
//! link stands, and a send tagged with the transfer's class.

use kouneli_link::LinkId;
use kouneli_types::{Destination, InterfaceId};

use super::{LinkSend, Links};

/// Sequence numbers a link carries (D24).
const SEQUENCES: u32 = 1 << 16;

/// Where a link stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkState {
    /// It closed, or never was.
    Gone,
    /// Its handshake hasn't finished.
    Opening,
    /// It carries messages: `left` more, with `outstanding` awaiting
    /// acknowledgement, of the `window` it may have (ADR 0020).
    Open {
        left: u32,
        outstanding: usize,
        window: usize,
    },
}

impl Links {
    /// The link this node started to `to`, open or opening.
    pub(crate) fn opened_to(&self, to: &Destination) -> Option<LinkId> {
        self.opened.get(to).copied()
    }

    /// The interface link `id` uses.
    pub(crate) fn interface_of(&self, id: LinkId) -> Option<InterfaceId> {
        self.info.get(&id.destination()).map(|info| info.interface)
    }

    /// Where link `id` stands.
    pub(crate) fn state(&self, id: LinkId) -> LinkState {
        match self.table.link(id) {
            // The table lends only open links; one still opening is held.
            None if self.info.contains_key(&id.destination()) => LinkState::Opening,
            None => LinkState::Gone,
            Some(link) if !link.is_established() => LinkState::Opening,
            Some(link) => LinkState::Open {
                left: self
                    .table
                    .next_sequence(id)
                    .map_or(0, |next| SEQUENCES.saturating_sub(next)),
                outstanding: link.outstanding(),
                window: link.window(),
            },
        }
    }

    /// Sends a transfer's `frame` on link `id`, tagged with its class's
    /// `rank` for retries (D60, D137).
    pub(crate) fn send_frame(
        &mut self,
        id: LinkId,
        frame: &[u8],
        rank: u8,
        now_us: u64,
    ) -> LinkSend {
        let Some(interface) = self.info.get(&id.destination()).map(|info| info.interface) else {
            return LinkSend::Busy;
        };
        let sequence = self.table.next_sequence(id);
        let sent = self.table.send_tagged(id, frame, Some(rank), now_us);
        self.sent(id, interface, sent, sequence, now_us)
    }
}

#[cfg(test)]
mod tests {
    use kouneli_link::{LinkId, LinkTable};
    use kouneli_types::limits::MTU;
    use kouneli_types::{Destination, InterfaceId};
    use kouneli_wire::{IdentityKeys, Packet};

    use super::LinkState;
    use crate::links::Links;

    #[test]
    fn a_link_answered_but_not_yet_established_is_opening() {
        let keys = IdentityKeys::generate().unwrap();
        let to = Destination::from_bytes([3; 16]);
        let mut peer = LinkTable::new(4);
        let (_, request) = peer.initiate(to, &keys.public(), 0).unwrap();
        let bytes = request.packet().encode(MTU).unwrap();
        let request = Packet::parse(&bytes, MTU).unwrap();
        let mut links = Links::new();
        links.accept_request(&keys, to, &request, InterfaceId::new(1), 0);
        let id = LinkId::of_request(&request);
        assert_eq!(links.state(id), LinkState::Opening);
        let (stranger, _) = peer.initiate(to, &keys.public(), 0).unwrap();
        assert_eq!(links.state(stranger), LinkState::Gone);
    }
}
