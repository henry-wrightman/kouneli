//! The window on each link (ADR 0020). As receiver, a node takes up to
//! [`CHANNEL_WINDOW_MAX`] messages ahead on a link while its peer has a
//! transfer in progress here, and the usual window otherwise, telling the
//! peer with a window frame when it widens. As sender, it takes what its
//! peer allows, and the usual window again once its transfer is received or
//! refused. A peer that never sends a window frame keeps the usual window.

use kouneli_link::{CHANNEL_WINDOW, CHANNEL_WINDOW_MAX, EARLY_AHEAD_MAX, LinkId, LinkPacket};
use kouneli_transfer::Frame;
use kouneli_types::{Destination, InterfaceId};
use kouneli_wire::Packet;

use super::{Links, Produced};

impl Links {
    /// Marks `interface` under [`crate::LOW_BANDWIDTH_BPS`] (spec §13), so
    /// links on it keep the usual window, or not.
    pub(crate) fn set_slow(&mut self, interface: InterfaceId, slow: bool) {
        if slow {
            self.slow.insert(interface);
        } else {
            self.slow.remove(&interface);
        }
    }

    /// Whether `interface` is marked slow.
    pub(crate) fn is_slow(&self, interface: InterfaceId) -> bool {
        self.slow.contains(&interface)
    }

    /// Widens what link `id` takes while its peer has a transfer in
    /// progress here, on an interface that isn't slow, and tells the peer
    /// with a window frame; or narrows it once none is. Narrowing needs no
    /// frame: the peer goes back to the usual window when it hears its
    /// transfer received or refused. A widening that can't be sent yet is
    /// tried again with the transfer's next frame.
    pub(super) fn sync_window(&mut self, id: LinkId, now_us: u64, produced: &mut Produced) {
        if !self.is_fast(id) || !self.reassembly.holds(id.destination()) {
            self.table.set_accept_span(id, CHANNEL_WINDOW);
            return;
        }
        // While the table holds the most it takes far ahead, a new transfer
        // keeps the usual window.
        let full = self.table.early() >= EARLY_AHEAD_MAX;
        let wide = self
            .table
            .link(id)
            .is_none_or(|link| link.accept_span() == CHANNEL_WINDOW_MAX);
        if full || wide {
            return;
        }
        let span = u16::try_from(CHANNEL_WINDOW_MAX).unwrap_or(u16::MAX);
        if let Some(told) = self.reply(id, &Frame::Window { span }, now_us) {
            self.table.set_accept_span(id, CHANNEL_WINDOW_MAX);
            produced.frames.push(told);
        }
    }

    /// Takes the span the peer allows on link `id`, one this node opened, if
    /// `bytes` is a window frame and the link's interface isn't slow.
    pub(super) fn take_window(&mut self, id: LinkId, bytes: &[u8]) {
        if let Ok(Frame::Window { span }) = Frame::parse(bytes)
            && self.is_fast(id)
        {
            self.table.set_send_limit(id, usize::from(span));
        }
    }

    /// Sends no further than the usual window on link `id`, one this node
    /// opened, once its transfer there is received or refused.
    pub(crate) fn narrow(&mut self, id: LinkId) {
        self.table.set_send_limit(id, CHANNEL_WINDOW);
    }

    /// Whether the signature check `packet` needs is one the node's own
    /// sending covers, so it spends no budget (ADR 0020): an acknowledgement
    /// of a message's first transmission on a link this node opened, on an
    /// interface that isn't slow. A responder's messages answer its peer, who
    /// could make them as it liked.
    pub(crate) fn check_is_covered(&self, packet: &Packet<'_>) -> bool {
        self.is_fast(LinkId::from_destination(packet.destination))
            && self.table.check_is_covered(packet)
    }

    /// Closes the link `link` names if it holds no transfer here but still
    /// holds messages behind a gap: after a transfer on it is dropped or
    /// stalls, which an honest sender's retries would have prevented, so the
    /// messages it holds don't keep others from the room they share.
    pub(super) fn close_if_stuck(
        &mut self,
        link: Destination,
    ) -> Option<(InterfaceId, LinkPacket)> {
        let id = self.info.get(&link)?.id;
        let stuck =
            !self.reassembly.holds(link) && self.table.link(id).is_some_and(|l| l.early_len() > 0);
        stuck.then(|| self.close(id)).flatten()
    }

    /// Whether link `id` is on an interface that isn't slow.
    fn is_fast(&self, id: LinkId) -> bool {
        self.info
            .get(&id.destination())
            .is_some_and(|info| !self.slow.contains(&info.interface))
    }
}
