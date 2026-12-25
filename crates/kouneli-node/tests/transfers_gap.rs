//! Messages a receiver holds behind a gap (ADR 0020, D148): a transfer that
//! ends leaves its link open for the gap to fill, and a link that holds many
//! behind one gap too long is closed, so strangers can't keep the room every
//! link shares.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(
    dead_code,
    reason = "the helpers are shared; these tests drive a peer by hand"
)]
mod common;

use common::{LINK, NOW, aspect, engine, keys};
use kouneli_core::Inbound;
use kouneli_link::{
    CONTEXT_KEEPALIVE, GAP_MAX_US, KEEPALIVE_US, LinkEvent, LinkId, LinkPacket, LinkTable,
};
use kouneli_node::Engine;
use kouneli_route::Millis;
use kouneli_transfer::{Frame, Outgoing, STALL_US, message};
use kouneli_types::limits::MTU;
use kouneli_types::{Destination, Priority};
use kouneli_wire::Packet;

fn later(now: Millis, ms: u64) -> Millis {
    Millis(now.0.checked_add(ms).unwrap())
}

fn micros(now: Millis) -> u64 {
    now.0.checked_mul(1_000).unwrap()
}

/// The first frame of transfer `id`.
fn start(id: u32) -> Vec<u8> {
    let mut outgoing = Outgoing::new(id, vec![Priority::Bulk.rank(); 900]).unwrap();
    outgoing.next_frame().unwrap()
}

/// Peers with links to one of the engine's destinations, driven by hand.
struct Remote {
    table: LinkTable,
    to: Destination,
}

/// An engine on an interface of `bitrate_bps`, its destination's stream,
/// and peers yet to open a link to it.
fn remote(bitrate_bps: u64) -> (Engine, Inbound, Remote) {
    let (mut b, inboxes) = engine(10);
    b.close_interface(LINK);
    assert!(b.open_interface(LINK, bitrate_bps, false, NOW));
    let to = b.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    while b.next_frame(NOW).is_some() {}
    let table = LinkTable::new(256);
    (b, stream, Remote { table, to })
}

fn hand(b: &mut Engine, packet: &LinkPacket, now: Millis) {
    b.receive(LINK, &packet.packet().encode(MTU).unwrap(), now);
}

impl Remote {
    fn open(&mut self, b: &mut Engine, now: Millis) -> LinkId {
        let public = keys(10).public();
        let (id, request) = self.table.initiate(self.to, &public, micros(now)).unwrap();
        hand(b, &request, now);
        self.hear(b, now);
        assert!(self.table.link(id).unwrap().is_established());
        id
    }

    /// A message on `id`, not yet handed over.
    fn seal(&mut self, id: LinkId, bytes: &[u8], now: Millis) -> LinkPacket {
        self.table.send(id, bytes, micros(now)).unwrap()
    }

    /// Hands `b` a message on `id` and hears what it says.
    fn send(&mut self, b: &mut Engine, id: LinkId, bytes: &[u8], now: Millis) -> Vec<Vec<u8>> {
        let packet = self.seal(id, bytes, now);
        hand(b, &packet, now);
        self.hear(b, now)
    }

    /// Takes every frame `b` has waiting, answering the links' own packets,
    /// and returns the messages in them.
    fn hear(&mut self, b: &mut Engine, now: Millis) -> Vec<Vec<u8>> {
        let mut heard = Vec::new();
        while let Some((_, bytes)) = b.next_frame(now) {
            let packet = Packet::parse(&bytes, MTU).unwrap();
            let Ok(output) = self.table.handle(&packet, micros(now)) else {
                continue;
            };
            for reply in &output.send {
                hand(b, reply, now);
            }
            for event in output.events {
                if let LinkEvent::Messages(_, messages) = event {
                    heard.extend(messages);
                }
            }
        }
        heard
    }

    /// Hands `b` the keepalives due, and none of the retries.
    fn keep_alive(&mut self, b: &mut Engine, now: Millis) {
        for packet in self.table.poll(micros(now)).send {
            if packet.packet().context == CONTEXT_KEEPALIVE {
                hand(b, &packet, now);
            }
        }
        self.hear(b, now);
    }

    /// Opens a link and leaves as many messages as `b` takes behind a gap on
    /// it, its transfer aborted. Whether `b` stopped taking them for want of
    /// room.
    fn leave_a_gap(&mut self, b: &mut Engine, now: Millis) -> bool {
        let id = self.open(b, now);
        assert!(self.table.set_send_limit(id, 64));
        assert_eq!(self.send(b, id, &start(1), now), [window()]);
        let abort = self.seal(id, &Frame::Abort { id: 1 }.encode().unwrap(), now);
        let _gap = self.seal(id, b"\xff", now);
        let mut refused = false;
        for _ in 3..=64 {
            self.send(b, id, &message(&[4, 1]).unwrap(), now);
            refused = self.table.link(id).unwrap().outstanding() > 2;
            if refused {
                break;
            }
        }
        hand(b, &abort, now);
        self.hear(b, now);
        refused
    }
}

fn window() -> Vec<u8> {
    Frame::Window { span: 64 }.encode().unwrap()
}

/// A message lost a moment before a transfer on its link stalls is sent
/// again, and it and the one waiting behind it both arrive.
#[test]
fn a_stalled_transfer_leaves_its_link_open_for_the_gap_to_fill() {
    for bitrate_bps in [5_000, 10_000_000] {
        let (mut b, stream, mut peer) = remote(bitrate_bps);
        let id = peer.open(&mut b, NOW);
        peer.send(&mut b, id, &start(1), NOW);
        let stalled = later(NOW, STALL_US / 1_000);
        let before = Millis(stalled.0.checked_sub(100).unwrap());
        let class = Priority::Consensus.rank();
        let _lost = peer.seal(id, &message(&[class, 7]).unwrap(), before);
        peer.send(&mut b, id, &message(&[class, 8]).unwrap(), before);
        assert_eq!(peer.table.link(id).unwrap().outstanding(), 1);
        b.tick(stalled);
        assert_eq!((b.transfers_receiving(), b.links()), (0, 1));
        let refusal = Frame::Refuse { id: 1 }.encode().unwrap();
        assert_eq!(peer.hear(&mut b, stalled), [refusal]);
        let retry = later(stalled, 1_000);
        for packet in peer.table.poll(micros(retry)).send {
            hand(&mut b, &packet, retry);
        }
        assert_eq!(stream.try_recv().unwrap().payload.as_ref(), [7]);
        assert_eq!(stream.try_recv().unwrap().payload.as_ref(), [8]);
    }
}

/// Strangers fill the room for messages far ahead, their transfers already
/// over, so nothing of theirs is left to stall. While it's full a new
/// transfer keeps the usual window; their links close once their gaps have
/// lasted too long, and the next transfer widens it again.
#[test]
fn strangers_gaps_hold_the_shared_room_only_so_long() {
    let (mut b, _stream, mut peer) = remote(10_000_000);
    let mut now = NOW;
    while !peer.leave_a_gap(&mut b, now) {
        now = later(now, 1_000);
    }
    assert_eq!(b.transfers_receiving(), 0);
    let strangers = b.links();
    assert!(strangers > 128, "{strangers}");
    let honest = peer.open(&mut b, now);
    assert!(peer.send(&mut b, honest, &start(1), now).is_empty());
    let over = later(now, GAP_MAX_US / 1_000);
    peer.keep_alive(&mut b, later(now, KEEPALIVE_US / 1_000));
    b.tick(Millis(over.0.checked_sub(1).unwrap()));
    assert_eq!(b.links(), 2, "the last stranger's gap has a moment left");
    b.tick(over);
    assert_eq!(b.links(), 1);
    peer.hear(&mut b, over);
    assert_eq!(peer.send(&mut b, honest, &start(2), over), [window()]);
}
