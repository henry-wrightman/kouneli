//! Switching relaying on and off while a node runs (spec §14, decision
//! register D73): an app relays while charging and stops on battery. A relay
//! switched off forwards nothing and forgets what it relayed.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_node::Engine;
use kouneli_types::{Destination, Priority};
use kouneli_wire::PacketType;

#[expect(dead_code, reason = "the line helpers are shared")]
mod chain;

use chain::{BACK, LATER, ON, aspect, flood, parse, take, three};

/// A sends `payload` as a single packet, and the relay takes it. Returns
/// what the relay passes on toward B.
fn across(line: &mut [Engine], to: &Destination, payload: &[u8]) -> Vec<Vec<u8>> {
    line[0].send(to, Priority::Payment, payload, LATER).unwrap();
    let sent = take(&mut line[0], ON, LATER);
    let data = sent
        .iter()
        .find(|bytes| parse(bytes).flags.packet_type == PacketType::Data)
        .unwrap();
    line[1].receive(BACK, data, LATER);
    take(&mut line[1], ON, LATER)
}

#[test]
fn a_relay_switched_off_forwards_nothing_until_switched_on() {
    let (mut line, b_inboxes, to) = three();
    let _stream = b_inboxes.stream(to, &aspect());
    line[0].set_open_links(false);
    line[2].set_prove_deliveries(true);
    assert_eq!(across(&mut line, &to, b"one").len(), 1);
    assert_eq!(line[1].reverse_entries(), 1);

    line[1].set_transport(false);
    assert!(!line[1].is_transport());
    assert_eq!(line[1].reverse_entries(), 0, "no proof to pass back");
    assert!(across(&mut line, &to, b"two").is_empty());

    line[1].set_transport(true);
    assert!(line[1].is_transport());
    assert_eq!(across(&mut line, &to, b"three").len(), 1);
}

#[test]
fn a_relay_switched_off_forgets_the_links_it_relayed() {
    let (mut line, b_inboxes, to) = three();
    let _stream = b_inboxes.stream(to, &aspect());
    line[0].send(&to, Priority::Payment, b"m", LATER).unwrap();
    for bytes in take(&mut line[0], ON, LATER) {
        line[1].receive(BACK, &bytes, LATER);
    }
    flood(&mut line, LATER);
    assert_eq!(line[1].relay_links(), 1);

    line[1].set_transport(false);
    assert_eq!(line[1].relay_links(), 0);
    line[1].set_transport(false);
    assert!(!line[1].is_transport(), "switching off twice is harmless");
}
