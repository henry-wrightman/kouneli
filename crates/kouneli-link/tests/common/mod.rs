//! Helpers shared by the link table tests: two tables and a link between
//! them.

use kouneli_link::{LinkEvent, LinkId, LinkPacket, LinkTable, Output};
use kouneli_types::Destination;
use kouneli_types::limits::LINK_TABLE_MAX;
use kouneli_wire::IdentityKeys;

pub fn dest() -> Destination {
    Destination::from_bytes([7; 16])
}

pub struct Peers {
    pub keys: IdentityKeys,
    pub a: LinkTable,
    pub b: LinkTable,
}

pub fn peers() -> Peers {
    Peers {
        keys: IdentityKeys::generate().unwrap(),
        a: LinkTable::new(LINK_TABLE_MAX),
        b: LinkTable::new(LINK_TABLE_MAX),
    }
}

pub fn only(output: &Output) -> &LinkPacket {
    assert_eq!(output.send.len(), 1, "{output:?}");
    &output.send[0]
}

/// Opens a link from `a` to `b`: request at 0, proof back at 1 000 µs, RTT
/// packet at `b` at 2 000. `b` hasn't been heard from since the proof.
pub fn open(p: &mut Peers) -> LinkId {
    let (id, request) = p.a.initiate(dest(), &p.keys.public(), 0).unwrap();
    let out =
        p.b.accept_request(&p.keys, dest(), &request.packet(), 0)
            .unwrap();
    assert!(out.events.is_empty());
    let out = p.a.handle(&only(&out).packet(), 1_000).unwrap();
    assert_eq!(out.events, [LinkEvent::Established(id)]);
    let out = p.b.handle(&only(&out).packet(), 2_000).unwrap();
    assert_eq!(out.events, [LinkEvent::Established(id)]);
    assert!(out.send.is_empty());
    id
}

/// Sends `message` from `from` to `to` and delivers the acknowledgement.
pub fn exchange(from: &mut LinkTable, to: &mut LinkTable, id: LinkId, message: &[u8], now: u64) {
    let packet = from.send(id, message, now).unwrap();
    let out = to.handle(&packet.packet(), now).unwrap();
    assert_eq!(
        out.events,
        [LinkEvent::Messages(id, vec![message.to_vec()])]
    );
    let ack = from.handle(&only(&out).packet(), now).unwrap();
    assert!(ack.send.is_empty());
    assert!(matches!(ack.events[..], [LinkEvent::Acknowledged(acked, _)] if acked == id));
}
