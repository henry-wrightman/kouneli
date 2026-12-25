//! What links hand the node: messages and transfers to deliver (D26,
//! D137), answers to its own transfers, acknowledgements that settle
//! receipts (D61), and closes.

use kouneli_link::{LinkEvent, LinkId, LinkPacket, Output};
use kouneli_transfer::{Delivered, Frame};
use kouneli_types::{Destination, InterfaceId, Priority};

use super::{Arrival, Links, Produced};

/// What a link's responder said of one of this node's transfers (D137).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// It has the whole transfer, checked and queued for its application.
    Received(u32),
    /// It refused or dropped it.
    Refused(u32),
}

impl Links {
    pub(super) fn process(&mut self, output: Output, now_us: u64) -> Produced {
        let mut produced = Produced::default();
        for packet in output.send {
            let link = packet.packet().destination;
            if let Some(info) = self.info.get(&link) {
                produced.frames.push((info.interface, packet));
            }
        }
        for event in output.events {
            match event {
                LinkEvent::Messages(id, messages) => {
                    self.take_messages(id, &messages, now_us, &mut produced);
                }
                LinkEvent::Closed(id, _) => self.forget(id.destination()),
                LinkEvent::Acknowledged(id, sequence) => {
                    self.receipts.acknowledged(id.destination(), sequence);
                }
                _ => {}
            }
        }
        produced
    }

    /// Takes a link's messages. A responder delivers messages and finished
    /// transfers to the destination its link serves; an initiator delivers
    /// nothing from a link (D31), and reads only answers to its transfers.
    fn take_messages(
        &mut self,
        id: LinkId,
        messages: &[Vec<u8>],
        now_us: u64,
        produced: &mut Produced,
    ) {
        let Some(info) = self.info.get(&id.destination()) else {
            return;
        };
        if info.peer.is_some() {
            for bytes in messages {
                self.take_window(id, bytes);
            }
            produced.answers.extend(
                messages
                    .iter()
                    .filter_map(|bytes| answer(bytes))
                    .map(|a| (id, a)),
            );
            return;
        }
        let destination = info.destination;
        for bytes in messages {
            self.take_frame(id, destination, bytes, now_us, produced);
        }
    }

    /// Takes one frame on a responder's link. A finished transfer goes on
    /// with its ID, so the node answers once the stream takes or drops it;
    /// one refused or dropped here, or with no class, is refused back (D26,
    /// D137, D138).
    fn take_frame(
        &mut self,
        id: LinkId,
        destination: Destination,
        bytes: &[u8],
        now_us: u64,
        produced: &mut Produced,
    ) {
        let received = self.reassembly.receive(id.destination(), bytes, now_us);
        // A start may drop other links' transfers to make room (ADR 0020).
        let dropped = self.reassembly.take_dropped();
        self.refuse_transfers(&dropped, now_us, produced);
        let reply = match received {
            Ok(Some(Delivered::Message(body))) => {
                produced.arrivals.extend(arrival(destination, body, None));
                None
            }
            Ok(Some(Delivered::Transfer {
                id: transfer,
                payload,
            })) => match arrival(destination, payload, Some((id, transfer))) {
                Some(arrival) => {
                    produced.arrivals.push(arrival);
                    None
                }
                None => Some(Frame::Refuse { id: transfer }),
            },
            Ok(_) => None,
            Err(refused) => refused.id.map(|transfer| Frame::Refuse { id: transfer }),
        };
        self.sync_window(id, now_us, produced);
        let reply = reply.and_then(|frame| self.reply(id, &frame, now_us));
        produced.frames.extend(reply);
    }

    /// A responder's answer on link `id`, and the interface it goes on. It
    /// goes untagged, so the node queues it in `control` (D60, D137). One
    /// the link can't take now is dropped: the sender stops waiting for it
    /// once its transfer goes quiet.
    pub(crate) fn reply(
        &mut self,
        id: LinkId,
        frame: &Frame<'_>,
        now_us: u64,
    ) -> Option<(InterfaceId, LinkPacket)> {
        let interface = self.info.get(&id.destination())?.interface;
        let bytes = frame.encode().ok()?;
        let packet = self.table.send_tagged(id, &bytes, None, now_us).ok()?;
        Some((interface, packet))
    }
}

/// A message or transfer for `destination`, its class byte taken off (D29),
/// or `None` if it has no class.
fn arrival(
    destination: Destination,
    mut body: Vec<u8>,
    transfer: Option<(LinkId, u32)>,
) -> Option<Arrival> {
    let &rank = body.first()?;
    let &class = Priority::ALL.get(usize::from(rank))?;
    body.drain(..1);
    Some(Arrival {
        destination,
        class,
        payload: body,
        transfer,
    })
}

/// A responder's answer to one of this node's transfers, if `bytes` is
/// one.
fn answer(bytes: &[u8]) -> Option<Answer> {
    match Frame::parse(bytes) {
        Ok(Frame::Received { id }) => Some(Answer::Received(id)),
        Ok(Frame::Refuse { id }) => Some(Answer::Refused(id)),
        _ => None,
    }
}

/// The rank of the class one of this node's link messages, and its
/// retries, queue in (D60): an application message's class byte, or `bulk`
/// for anything else.
pub(super) fn class_rank(message: &[u8]) -> Option<u8> {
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
    use kouneli_transfer::message;
    use kouneli_types::Priority;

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
