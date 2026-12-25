//! Links sharing one interface's inbound budget (decision register D30,
//! D59): a flood on one link, such as a replayed packet sent over and over
//! from behind a relay, delays another link's messages by at most a second.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use bytes::Bytes;
use common::{LINK, NOW, aspect, engine, pump};
use kouneli_node::{Engine, INBOUND_PACKETS_PER_SECOND_FAST};
use kouneli_route::Millis;
use kouneli_types::Priority;

/// Opens a link from `from`, which has heard the destination's announce,
/// to `to`, both on [`LINK`].
fn open_link(from: &mut Engine, to: &mut Engine, destination: &kouneli_types::Destination) {
    from.send(destination, Priority::Bulk, b"hello", NOW)
        .unwrap();
    pump(from, to);
    pump(to, from);
    pump(from, to);
    assert_eq!(from.links(), 1);
}

/// The next frame `from` sends for `payload`, on its link.
fn link_frame(from: &mut Engine, to: &kouneli_types::Destination, payload: &[u8]) -> Vec<u8> {
    from.send(to, Priority::Consensus, payload, NOW).unwrap();
    let (_, frame) = from.next_frame(NOW).unwrap();
    frame
}

#[test]
fn a_flood_on_one_link_delays_another_by_at_most_a_second() {
    let (mut node, inboxes) = engine(10);
    let to = node.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    let (mut flooder, _) = engine(1);
    let (mut peer, _) = engine(2);
    let announce: Vec<Vec<u8>> = std::iter::from_fn(|| node.next_frame(NOW))
        .map(|(_, frame)| frame)
        .collect();
    for frame in &announce {
        flooder.receive(LINK, frame, NOW);
        peer.receive(LINK, frame, NOW);
    }
    // Both arrive on the node's one interface, as from behind a relay.
    open_link(&mut flooder, &mut node, &to);
    open_link(&mut peer, &mut node, &to);
    while stream.try_recv().is_some() {}
    let replayed = link_frame(&mut flooder, &to, b"flood");
    let vote = link_frame(&mut peer, &to, b"vote");
    // In the first second the flood comes first and takes the budget.
    let first = Millis(NOW.0.checked_add(2_000).unwrap());
    for _ in 0..150 {
        node.receive(LINK, &replayed, first);
    }
    node.receive(LINK, &vote, first);
    // A second later the flood comes first again, but the peer's link has
    // claimed a share, so its retry gets through.
    let next = Millis(first.0.checked_add(1_000).unwrap());
    for _ in 0..150 {
        node.receive(LINK, &replayed, next);
    }
    node.receive(LINK, &vote, next);
    let got: Vec<Bytes> = std::iter::from_fn(|| stream.try_recv())
        .map(|message| message.payload)
        .collect();
    assert!(got.contains(&Bytes::from_static(b"vote")), "{got:?}");
}

#[test]
fn packets_on_a_link_spend_the_interface_budget() {
    let (mut node, inboxes) = engine(10);
    let to = node.register(&aspect(), NOW);
    let stream = inboxes.stream(to, &aspect());
    let (mut flooder, _) = engine(1);
    let (mut sender, _) = engine(2);
    sender.set_open_links(false);
    let announce: Vec<Vec<u8>> = std::iter::from_fn(|| node.next_frame(NOW))
        .map(|(_, frame)| frame)
        .collect();
    for frame in &announce {
        flooder.receive(LINK, frame, NOW);
        sender.receive(LINK, frame, NOW);
    }
    open_link(&mut flooder, &mut node, &to);
    while stream.try_recv().is_some() {}
    let replayed = link_frame(&mut flooder, &to, b"flood");
    let singles: Vec<Vec<u8>> = (0..5_u8)
        .map(|n| {
            sender.send(&to, Priority::Bulk, &[n], NOW).unwrap();
            sender.next_frame(NOW).unwrap().1
        })
        .collect();
    // Nothing else asked last second, so the link may take all the budget
    // but the reserve, which serves only each flow's first packets.
    let later = Millis(NOW.0.checked_add(2_000).unwrap());
    for _ in 0..INBOUND_PACKETS_PER_SECOND_FAST {
        node.receive(LINK, &replayed, later);
    }
    for single in &singles {
        node.receive(LINK, single, later);
    }
    let got: Vec<Bytes> = std::iter::from_fn(|| stream.try_recv())
        .map(|message| message.payload)
        .collect();
    assert_eq!(
        got,
        [
            Bytes::from_static(b"flood"),
            Bytes::from_static(&[0]),
            Bytes::from_static(&[1])
        ]
    );
}
