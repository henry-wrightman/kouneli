//! What links hand the node: messages and transfers to deliver (D26,
//! D137), answers to its own transfers, acknowledgements that settle
//! receipts (D61), and closes.

use kouneli_link::{LinkEvent, LinkId, Output};
use kouneli_transfer::{Delivered, Frame};
use kouneli_types::{Destination, Priority};

use super::{Links, Produced};

/// What a link's responder said of one of this node's transfers (D137).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// It has the whole transfer, checked.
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

    /// Takes one frame on a responder's link. A finished transfer is
    /// delivered and the sender told it arrived; one refused or dropped,
    /// or with no class, is refused back (D26, D137).
    fn take_frame(
        &mut self,
        id: LinkId,
        destination: Destination,
        bytes: &[u8],
        now_us: u64,
        produced: &mut Produced,
    ) {
        let reply = match self.reassembly.receive(id.destination(), bytes, now_us) {
            Ok(Some(Delivered::Message(body))) => {
                produced.deliveries.extend(delivery(destination, body));
                None
            }
            Ok(Some(Delivered::Transfer {
                id: transfer,
                payload,
            })) => Some(match delivery(destination, payload) {
                Some(delivered) => {
                    produced.deliveries.push(delivered);
                    Frame::Received { id: transfer }
                }
                None => Frame::Refuse { id: transfer },
            }),
            Ok(_) => None,
            Err(refused) => refused.id.map(|transfer| Frame::Refuse { id: transfer }),
        };
        if let Some(reply) = reply {
            self.reply(id, &reply, now_us, produced);
        }
    }

    /// Sends a responder's answer on link `id`. It goes untagged, so the
    /// node queues it in `control` (D60, D137). One the link can't take now
    /// is dropped: the sender stops waiting for it once its transfer goes
    /// quiet.
    pub(super) fn reply(
        &mut self,
        id: LinkId,
        frame: &Frame<'_>,
        now_us: u64,
        produced: &mut Produced,
    ) {
        let Some(info) = self.info.get(&id.destination()) else {
            return;
        };
        let interface = info.interface;
        let Ok(bytes) = frame.encode() else {
            return;
        };
        if let Ok(packet) = self.table.send_tagged(id, &bytes, None, now_us) {
            produced.frames.push((interface, packet));
        }
    }
}

/// A message or transfer for `destination`, its class byte taken off (D29),
/// or `None` if it has no class.
fn delivery(
    destination: Destination,
    mut body: Vec<u8>,
) -> Option<(Destination, Priority, Vec<u8>)> {
    let &rank = body.first()?;
    let &class = Priority::ALL.get(usize::from(rank))?;
    body.drain(..1);
    Some((destination, class, body))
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
