//! One address on every interface (spec §5, ID-1): a node's destination is
//! fixed by its identity and the aspect, so it's the same on each interface
//! it announces on, whatever the medium and whenever the interface opened.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::collections::BTreeSet;

use kouneli_node::{ANNOUNCE_INTERVAL, Engine};
use kouneli_route::Millis;
use kouneli_types::{Destination, InterfaceId, Priority};
use kouneli_wire::{Announce, PacketType};
use bytes::Bytes;

#[expect(
    dead_code,
    reason = "the line helpers are shared; these tests wire their own neighbours"
)]
mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, keys, node, parse, take};

/// A third interface, on a shared medium, opened after registering.
const SHARED: InterfaceId = InterfaceId::new(3);

/// The destination of each verified announce `engine` has waiting, with the
/// interface it's for. Checks each one names the node's own identity.
fn announced(engine: &mut Engine, seed: u8, now: Millis) -> Vec<(InterfaceId, Destination)> {
    std::iter::from_fn(|| engine.next_frame(now))
        .filter_map(|(interface, bytes)| {
            let packet = parse(&bytes);
            if packet.flags.packet_type != PacketType::Announce {
                return None;
            }
            let verified = Announce::parse(&packet).unwrap().verify().unwrap();
            assert_eq!(verified.identity_hash(), keys(seed).public().hash());
            Some((interface, verified.destination()))
        })
        .collect()
}

/// Asserts `seen` covers exactly `interfaces`, each with `to` alone.
fn one_address(seen: &[(InterfaceId, Destination)], to: Destination, interfaces: &[InterfaceId]) {
    let on: BTreeSet<_> = seen.iter().map(|(interface, _)| *interface).collect();
    assert_eq!(on, interfaces.iter().copied().collect());
    assert!(seen.iter().all(|(_, destination)| *destination == to));
}

#[test]
fn id_1_a_destination_is_announced_with_one_address_on_every_interface() {
    let (mut b, _) = node(3, false);
    let to = b.register(&aspect(), NOW);
    one_address(&announced(&mut b, 3, NOW), to, &[BACK, ON]);
    assert!(b.open_interface(SHARED, 1_200, true, NOW));
    one_address(&announced(&mut b, 3, NOW), to, &[SHARED]);
    let due = NOW.saturating_add(ANNOUNCE_INTERVAL);
    b.tick(due);
    one_address(&announced(&mut b, 3, due), to, &[BACK, ON, SHARED]);
    assert_eq!(b.register(&aspect(), due), to, "registering again");
}

#[test]
fn id_1_neighbours_on_different_interfaces_reach_the_same_destination() {
    let (mut a, _) = node(1, false);
    let (mut c, _) = node(4, false);
    let (mut b, b_inboxes) = node(3, false);
    for sender in [&mut a, &mut c] {
        sender.set_open_links(false);
    }
    let to = b.register(&aspect(), NOW);
    let stream = b_inboxes.stream(to, &aspect());
    // `a` hears `b` on BACK, `c` hears it on ON.
    for (interface, bytes) in std::iter::from_fn(|| b.next_frame(NOW)) {
        let neighbour = if interface == BACK { &mut a } else { &mut c };
        neighbour.receive(ON, &bytes, NOW);
    }
    for (sender, arrives_on, text) in [(&mut a, BACK, "from a"), (&mut c, ON, "from c")] {
        assert!(sender.knows_path(&to, LATER));
        sender
            .send(&to, Priority::Bulk, text.as_bytes(), LATER)
            .unwrap();
        for bytes in take(sender, ON, LATER) {
            b.receive(arrives_on, &bytes, LATER);
        }
        let got = stream.try_recv().unwrap();
        assert_eq!(got.payload, Bytes::copy_from_slice(text.as_bytes()));
    }
}
