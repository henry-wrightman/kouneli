//! What bounds the links a relay carries (decision register D42): a cap per
//! interface and in all, expiry for unproven and quiet links, and closing
//! interfaces.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_link::{CONTEXT_LINK_CLOSE, HANDSHAKE_TIMEOUT_US, STALE_US};
use kouneli_node::{LINK_IDLE_US, RELAY_LINKS_PER_INTERFACE};
use kouneli_route::Millis;
use kouneli_types::Priority;
use kouneli_wire::{Packet, PacketType};

mod chain;

use chain::{BACK, LATER, NOW, ON, aspect, flood, node, parse, take, three, transport_id};

fn after(us: u64) -> Millis {
    Millis(LATER.0.checked_add(us.checked_div(1_000).unwrap()).unwrap())
}

fn less(us: u64, by: u64) -> u64 {
    us.checked_sub(by).unwrap()
}

/// A link request through the relay (seed 2) to `to`, with payload `n`.
fn request(to: kouneli_types::Destination, n: usize) -> Vec<u8> {
    let mut payload = [0_u8; 64];
    payload[..8].copy_from_slice(&n.to_le_bytes());
    let mut flags = parse(&chain::through(to, Some(transport_id(2)), 0, b"")).flags;
    flags.packet_type = PacketType::LinkRequest;
    Packet {
        flags,
        hops: 0,
        transport_id: Some(transport_id(2)),
        destination: to,
        context: 0,
        payload: &payload,
    }
    .encode(kouneli_types::limits::MTU)
    .unwrap()
}

#[test]
fn res_1_one_interface_holds_at_most_its_share_of_relayed_links() {
    let (mut line, _, to) = three();
    for n in 0..=RELAY_LINKS_PER_INTERFACE {
        let now = Millis(
            LATER
                .0
                .checked_add(u64::try_from(n).unwrap().checked_mul(10).unwrap())
                .unwrap(),
        );
        line[1].receive(BACK, &request(to, n), now);
        let passed = take(&mut line[1], ON, now).len();
        assert_eq!(
            passed,
            usize::from(n < RELAY_LINKS_PER_INTERFACE),
            "request {n}"
        );
    }
    assert_eq!(line[1].relay_links(), RELAY_LINKS_PER_INTERFACE);
}

#[test]
fn an_unproven_link_is_forgotten_after_the_handshake_timeout() {
    let (mut line, _, to) = three();
    line[1].receive(BACK, &request(to, 1), LATER);
    line[1].tick(after(less(HANDSHAKE_TIMEOUT_US, 1_000)));
    assert_eq!(line[1].relay_links(), 1);
    line[1].tick(after(HANDSHAKE_TIMEOUT_US));
    assert_eq!(line[1].relay_links(), 0);
}

#[test]
fn a_proven_link_lasts_while_used_and_is_forgotten_once_quiet() {
    let (mut line, _, to) = three();
    line[0].send(&to, Priority::Payment, b"x", LATER).unwrap();
    flood(&mut line, LATER);
    assert_eq!(line[1].relay_links(), 1);
    line[1].tick(after(less(STALE_US, 1_000)));
    assert_eq!(
        line[1].relay_links(),
        1,
        "proven links outlive the handshake"
    );
    // A packet on the link keeps it.
    let used = after(less(STALE_US, 1_000));
    line[0].send(&to, Priority::Payment, b"y", used).unwrap();
    for bytes in take(&mut line[0], ON, used) {
        line[1].receive(BACK, &bytes, used);
    }
    line[1].tick(after(STALE_US.checked_add(1_000).unwrap()));
    assert_eq!(line[1].relay_links(), 1);
    line[1].tick(Millis(
        used.0
            .checked_add(STALE_US.checked_div(1_000).unwrap())
            .unwrap(),
    ));
    assert_eq!(line[1].relay_links(), 0);
}

#[test]
fn a_close_crossing_the_relay_does_not_keep_its_entry() {
    let (mut line, _, to) = three();
    line[0].send(&to, Priority::Payment, b"x", LATER).unwrap();
    flood(&mut line, LATER);
    assert_eq!(line[1].relay_links(), 1);
    // The initiator closes the idle link (D43), and the close crosses.
    let idle = after(LINK_IDLE_US);
    line[0].tick(idle);
    let close = take(&mut line[0], ON, idle);
    assert_eq!(close.len(), 1);
    assert_eq!(parse(&close[0]).context, CONTEXT_LINK_CLOSE);
    line[1].receive(BACK, &close[0], idle);
    assert_eq!(take(&mut line[1], ON, idle).len(), 1);
    // The relay can't authenticate it, so it neither forgets the link nor
    // renews it: the entry lasts as long as the link's last real traffic
    // allows.
    assert_eq!(line[1].relay_links(), 1);
    line[1].tick(after(STALE_US));
    assert_eq!(line[1].relay_links(), 0);
}

#[test]
fn closing_an_interface_forgets_the_links_across_it() {
    let (mut line, _, to) = three();
    line[1].receive(BACK, &request(to, 1), LATER);
    assert_eq!(line[1].relay_links(), 1);
    line[1].close_interface(ON);
    assert_eq!(line[1].relay_links(), 0, "the destination's side");
    let (mut line, _, to) = three();
    line[1].receive(BACK, &request(to, 1), LATER);
    line[1].close_interface(BACK);
    assert_eq!(line[1].relay_links(), 0, "the initiator's side");
}

#[test]
fn a_link_that_would_turn_back_on_its_own_interface_is_not_relayed() {
    // The relay hears the far end on the same interface the request
    // arrives on, as one radio would. The two directions can't be told
    // apart yet, so the request goes no further.
    let (mut r, _) = node(2, true);
    let (mut b, _) = node(3, false);
    let to = b.register(&aspect(), NOW);
    r.receive(BACK, &take(&mut b, BACK, NOW)[0], NOW);
    r.receive(BACK, &request(to, 1), LATER);
    assert_eq!((r.relay_links(), r.forwarded()), (0, 0));
    assert!(
        take(&mut r, BACK, LATER)
            .iter()
            .all(|bytes| parse(bytes).flags.packet_type == PacketType::Announce)
    );
}
