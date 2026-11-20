//! Links in the node engine (decision register D31): `ami-link`'s table,
//! plus which interface each link uses, which destination it serves, and
//! which peer the node opened it to.

use std::collections::BTreeMap;

use ami_link::{KEEPALIVE_US, LinkError, LinkEvent, LinkId, LinkPacket, LinkTable, Output};
use ami_transfer::{Frame, message};
use ami_types::limits::LINK_TABLE_MAX;
use ami_types::{Destination, IdentityHash, InterfaceId, LinkQuality, Priority, ReceiptResolver};
use ami_wire::{IdentityKeys, IdentityPublic, Packet, TransportId};

use crate::link_receipts::LinkReceipts;

/// How long a link this node opened may carry no message before the node
/// closes it (D43, *provisional*): as long as it may stay quiet before its
/// first keepalive, so an idle link closes rather than spend airtime on
/// keepalives, and frees its relays' slots.
pub const LINK_IDLE_US: u64 = KEEPALIVE_US;

/// One link's place in the node.
#[derive(Debug)]
struct Info {
    id: LinkId,
    interface: InterfaceId,
    /// The transport node this node's packets for the link go through, for
    /// a link it opened beyond its neighbours (D42).
    next_hop: Option<TransportId>,
    /// The destination the link serves.
    destination: Destination,
    /// The peer's identity, for a link this node opened.
    peer: Option<IdentityHash>,
    /// When this node started the link or last sent a message on it.
    last_used_us: u64,
}

/// What became of a message sent on a link.
#[derive(Debug)]
pub(crate) enum LinkSend {
    /// The link took it as this sequence number: send this packet.
    Sent(InterfaceId, LinkPacket, u32),
    /// The link's window is full; it stays open.
    Busy,
    /// The link can't take more and was closed, with its close packet.
    Closed(Option<(InterfaceId, LinkPacket)>),
}

/// What the links produced: frames to send, and messages to deliver.
#[derive(Debug, Default)]
pub(crate) struct Produced {
    pub(crate) frames: Vec<(InterfaceId, LinkPacket)>,
    pub(crate) deliveries: Vec<(Destination, Priority, Vec<u8>)>,
}

#[derive(Debug)]
pub(crate) struct Links {
    table: LinkTable,
    /// Keyed by the link's own destination, which its packets carry.
    info: BTreeMap<Destination, Info>,
    /// The link this node opened to each destination.
    opened: BTreeMap<Destination, LinkId>,
    /// Receipts for messages sent on those links (D61).
    receipts: LinkReceipts,
}

impl Links {
    pub(crate) fn new() -> Self {
        Self {
            table: LinkTable::new(LINK_TABLE_MAX).with_classifier(class_rank),
            info: BTreeMap::new(),
            opened: BTreeMap::new(),
            receipts: LinkReceipts::default(),
        }
    }

    /// Whether a link is opening or has a message waiting for its
    /// acknowledgement.
    pub(crate) fn is_busy(&self) -> bool {
        self.table.is_busy()
    }

    pub(crate) fn len(&self) -> usize {
        self.table.len()
    }

    /// Whether `link` is one of the links held.
    pub(crate) fn holds(&self, link: &Destination) -> bool {
        self.info.contains_key(link)
    }

    /// Whether `link` is one of the node's links and uses `interface`.
    pub(crate) fn uses(&self, link: &Destination, interface: InterfaceId) -> bool {
        matches!(self.info.get(link), Some(info) if info.interface == interface)
    }

    /// Whether this node has opened, or is opening, a link to `to`.
    pub(crate) fn has_link_to(&self, to: &Destination) -> bool {
        self.opened.contains_key(to)
    }

    /// The interface and next transport node of the link this node started
    /// to `to`.
    pub(crate) fn route_to(&self, to: &Destination) -> Option<(InterfaceId, Option<TransportId>)> {
        let id = self.opened.get(to)?;
        let info = self.info.get(&id.destination())?;
        Some((info.interface, info.next_hop))
    }

    /// Closes the link this node started to `to`, and returns its close
    /// packet if it has one.
    pub(crate) fn close_to(&mut self, to: &Destination) -> Option<(InterfaceId, LinkPacket)> {
        let id = *self.opened.get(to)?;
        self.close(id)
    }

    /// The open link this node started to `to`, if there is one.
    pub(crate) fn established_to(&self, to: &Destination) -> Option<LinkId> {
        let id = *self.opened.get(to)?;
        self.table
            .link(id)
            .is_some_and(ami_link::Link::is_established)
            .then_some(id)
    }

    /// Starts a link to `to` on `interface`, through `next_hop` if `to` is
    /// beyond this node's neighbours, and returns its request.
    pub(crate) fn start(
        &mut self,
        to: Destination,
        identity: &IdentityPublic,
        (interface, next_hop): (InterfaceId, Option<TransportId>),
        now_us: u64,
    ) -> Option<(InterfaceId, LinkPacket)> {
        let (id, request) = self.table.initiate(to, identity, now_us).ok()?;
        let info = Info {
            id,
            interface,
            next_hop,
            destination: to,
            peer: Some(identity.hash()),
            last_used_us: now_us,
        };
        self.info.insert(id.destination(), info);
        self.opened.insert(to, id);
        Some((interface, request))
    }

    /// Sends an application message on link `id`: a transfer frame holding
    /// the class byte and the payload (D29, D31).
    pub(crate) fn send(
        &mut self,
        id: LinkId,
        class: Priority,
        payload: &[u8],
        now_us: u64,
    ) -> LinkSend {
        let Some(interface) = self.info.get(&id.destination()).map(|info| info.interface) else {
            return LinkSend::Busy;
        };
        let mut body = Vec::with_capacity(payload.len().saturating_add(1));
        body.push(class.rank());
        body.extend_from_slice(payload);
        let Ok(frame) = message(&body) else {
            return LinkSend::Busy;
        };
        let sequence = self.table.next_sequence(id);
        match (self.table.send(id, &frame, now_us), sequence) {
            (Ok(packet), Some(sequence)) => {
                if let Some(info) = self.info.get_mut(&id.destination()) {
                    info.last_used_us = info.last_used_us.max(now_us);
                }
                LinkSend::Sent(interface, packet, sequence)
            }
            // Sent while the table had no number for it can't happen: only
            // an open link takes a message.
            (Ok(_), None) => LinkSend::Closed(self.close(id)),
            (Err(LinkError::WindowFull), _) => LinkSend::Busy,
            // Sequence numbers used up, or the link failed: a new one is
            // needed (D24).
            (Err(_), _) => LinkSend::Closed(self.close(id)),
        }
    }

    /// Settles `resolver` when the peer acknowledges message `sequence` on
    /// link `id`, or unconfirmed if the link goes first (D61).
    pub(crate) fn expect(&mut self, id: LinkId, sequence: u32, resolver: ReceiptResolver) {
        self.receipts.expect(id.destination(), sequence, resolver);
    }

    /// Gives up on every link message's receipt, as when the node stops.
    pub(crate) fn abandon_receipts(&mut self) {
        self.receipts = LinkReceipts::default();
    }

    /// Closes link `id` and forgets it.
    fn close(&mut self, id: LinkId) -> Option<(InterfaceId, LinkPacket)> {
        let interface = self.info.get(&id.destination()).map(|info| info.interface);
        let packet = self.table.close(id).ok().flatten();
        self.forget(id.destination());
        interface.zip(packet)
    }

    /// Answers a request to `destination`, one of `keys`' destinations,
    /// arriving on `interface`.
    pub(crate) fn accept_request(
        &mut self,
        keys: &IdentityKeys,
        destination: Destination,
        request: &Packet<'_>,
        interface: InterfaceId,
        now_us: u64,
    ) -> Produced {
        let id = LinkId::of_request(request);
        let Ok(output) = self
            .table
            .accept_request(keys, destination, request, now_us)
        else {
            return Produced::default();
        };
        // The responder answers on the request's interface; relays carry
        // the rest by the link's ID (D42).
        self.info.entry(id.destination()).or_insert(Info {
            id,
            interface,
            next_hop: None,
            destination,
            peer: None,
            last_used_us: now_us,
        });
        self.process(output)
    }

    /// Whether handing `packet` to the links would check a signature (D63).
    pub(crate) fn needs_signature_check(&self, packet: &Packet<'_>) -> bool {
        self.table.needs_signature_check(packet)
    }

    /// Takes a packet addressed to a link.
    pub(crate) fn handle(&mut self, packet: &Packet<'_>, now_us: u64) -> Produced {
        match self.table.handle(packet, now_us) {
            Ok(output) => self.process(output),
            Err(_) => Produced::default(),
        }
    }

    /// Runs the links' timers, after closing the links this node opened
    /// that have gone idle (D43). An idle link closes before its first
    /// keepalive would go out.
    pub(crate) fn poll(&mut self, now_us: u64) -> Produced {
        let idle: Vec<LinkId> = self
            .idle_deadlines()
            .filter(|(_, deadline)| now_us >= *deadline)
            .map(|(id, _)| id)
            .collect();
        let mut closes = Vec::new();
        for id in idle {
            closes.extend(self.close(id));
        }
        let output = self.table.poll(now_us);
        let mut produced = self.process(output);
        closes.append(&mut produced.frames);
        produced.frames = closes;
        produced
    }

    pub(crate) fn next_deadline_us(&self) -> Option<u64> {
        let idle = self.idle_deadlines().map(|(_, deadline)| deadline).min();
        self.table.next_deadline().into_iter().chain(idle).min()
    }

    /// When each link this node opened goes idle. A link with a message
    /// waiting for its acknowledgement isn't idle, even if the node woke
    /// late, so idle close never drops one; the retry's own timer wakes the
    /// node meanwhile.
    fn idle_deadlines(&self) -> impl Iterator<Item = (LinkId, u64)> + '_ {
        self.opened.values().filter_map(|id| {
            let info = self.info.get(&id.destination())?;
            let waiting = self
                .table
                .link(*id)
                .is_some_and(|link| link.outstanding() > 0);
            (!waiting).then(|| (*id, info.last_used_us.saturating_add(LINK_IDLE_US)))
        })
    }

    /// Closes every link on `interface`, which has closed. Their close
    /// packets would have nowhere to go, so none is sent.
    pub(crate) fn close_interface(&mut self, interface: InterfaceId) {
        let closing: Vec<(Destination, LinkId)> = self
            .info
            .iter()
            .filter(|(_, info)| info.interface == interface)
            .map(|(link, info)| (*link, info.id))
            .collect();
        for (link, id) in closing {
            let _ = self.table.close(id);
            self.forget(link);
        }
    }

    /// The round-trip time of the open link this node started to `peer`.
    pub(crate) fn quality(&self, peer: &IdentityHash) -> Option<LinkQuality> {
        self.opened.values().find_map(|id| {
            let info = self.info.get(&id.destination())?;
            if info.peer.as_ref() != Some(peer) {
                return None;
            }
            let rtt = self.table.link(*id)?.rtt_us()?;
            Some(LinkQuality::from_rtt(0, rtt))
        })
    }

    fn process(&mut self, output: Output) -> Produced {
        let mut produced = Produced::default();
        for packet in output.send {
            let link = packet.packet().destination;
            if let Some(info) = self.info.get(&link) {
                produced.frames.push((info.interface, packet));
            }
        }
        for event in output.events {
            match event {
                LinkEvent::Messages(id, messages) => self.deliver(id, messages, &mut produced),
                LinkEvent::Closed(id, _) => self.forget(id.destination()),
                LinkEvent::Acknowledged(id, sequence) => {
                    self.receipts.acknowledged(id.destination(), sequence);
                }
                _ => {}
            }
        }
        produced
    }

    /// Delivers a responder's messages to the destination its link serves.
    /// An initiator delivers nothing from a link (D31).
    fn deliver(&self, id: LinkId, messages: Vec<Vec<u8>>, produced: &mut Produced) {
        let Some(info) = self.info.get(&id.destination()) else {
            return;
        };
        if info.peer.is_some() {
            return;
        }
        for bytes in messages {
            let Ok(Frame::Message(body)) = Frame::parse(&bytes) else {
                continue;
            };
            let Some((&rank, payload)) = body.split_first() else {
                continue;
            };
            if let Some(&class) = Priority::ALL.get(usize::from(rank)) {
                produced
                    .deliveries
                    .push((info.destination, class, payload.to_vec()));
            }
        }
    }

    /// Drops a link's record, and its entry among those this node opened.
    fn forget(&mut self, link: Destination) {
        self.receipts.forget(link);
        if let Some(info) = self.info.remove(&link)
            && info.peer.is_some()
        {
            self.opened.remove(&info.destination);
        }
    }
}

/// The rank of the class one of this node's link messages, and its
/// retries, queue in (D60): an application message's class byte, or `bulk`
/// for anything else.
fn class_rank(message: &[u8]) -> Option<u8> {
    let rank = match Frame::parse(message) {
        Ok(Frame::Message(body)) => body
            .first()
            .copied()
            .filter(|&rank| Priority::ALL.get(usize::from(rank)).is_some()),
        _ => None,
    };
    Some(rank.unwrap_or(Priority::Bulk.rank()))
}

#[cfg(test)]
mod tests {
    use ami_transfer::message;
    use ami_types::Priority;

    use super::class_rank;

    #[test]
    fn a_message_has_its_class_and_anything_else_is_bulk() {
        let bulk = Some(Priority::Bulk.rank());
        assert_eq!(class_rank(&message(&[2, 9]).unwrap()), Some(2));
        assert_eq!(class_rank(&message(&[0]).unwrap()), Some(0));
        // A class byte past the last class, an empty message, and junk.
        assert_eq!(class_rank(&message(&[5, 9]).unwrap()), bulk);
        assert_eq!(class_rank(&message(&[]).unwrap()), bulk);
        assert_eq!(class_rank(&[0xff, 1, 2]), bulk);
    }
}
