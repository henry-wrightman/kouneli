//! Engines in a line, each joined to the next by a point-to-point interface,
//! where some are transport nodes (decision register D39).

use kouneli_core::{InboundConfig, Inboxes};
use kouneli_crypto::{Ed25519Secret, X25519Secret};
use kouneli_node::Engine;
use kouneli_route::{AdmissionConfig, Millis, RouterConfig};
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination, InterfaceId};
use kouneli_wire::{DestinationType, Flags, IdentityKeys, Packet, PacketType, Propagation};

/// Each node's interface towards the start of the line.
pub const BACK: InterfaceId = InterfaceId::new(1);
/// Each node's interface towards the end of the line.
pub const ON: InterfaceId = InterfaceId::new(2);
pub const NOW: Millis = Millis(1_000);
/// Late enough for any relay's budget to cover an announce.
pub const LATER: Millis = Millis(61_000);

pub fn keys(seed: u8) -> IdentityKeys {
    IdentityKeys::from_secrets(
        X25519Secret::from_bytes([seed; 32]),
        Ed25519Secret::from_bytes(&[seed.wrapping_add(1); 32]),
    )
}

/// The transport ID of the node made from `seed`: its identity hash.
pub fn transport_id(seed: u8) -> [u8; 16] {
    *keys(seed).public().hash().as_bytes()
}

/// A node with both interfaces open, relaying if `transport`.
pub fn node(seed: u8, transport: bool) -> (Engine, Inboxes) {
    node_with(seed, transport, AdmissionConfig::default())
}

/// As `node`, with the router's admission budgets set by the caller.
pub fn node_with(seed: u8, transport: bool, admission: AdmissionConfig) -> (Engine, Inboxes) {
    let inboxes = Inboxes::new(InboundConfig::default());
    let config = RouterConfig {
        transport: transport.then(|| transport_id(seed)),
        admission,
        ..RouterConfig::default()
    };
    let mut engine = Engine::new(keys(seed), config, inboxes.clone()).unwrap();
    for interface in [BACK, ON] {
        assert!(engine.open_interface(interface, 10_000_000, false, NOW));
    }
    (engine, inboxes)
}

/// Frames `from` has for `out`, in order.
pub fn take(from: &mut Engine, out: InterfaceId, now: Millis) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| from.next_frame_where(now, |interface| interface == out))
        .map(|(_, bytes)| bytes)
        .collect()
}

/// Moves every frame between neighbours in a line, both ways, until none is
/// left, so announces spread and packets arrive.
pub fn flood(line: &mut [Engine], now: Millis) {
    loop {
        let mut moved = false;
        for at in 1..line.len() {
            let (before, after) = line.split_at_mut(at);
            let (left, right) = (before.last_mut().unwrap(), after.first_mut().unwrap());
            for bytes in take(left, ON, now) {
                right.receive(BACK, &bytes, now);
                moved = true;
            }
            for bytes in take(right, BACK, now) {
                left.receive(ON, &bytes, now);
                moved = true;
            }
        }
        if !moved {
            return;
        }
    }
}

pub fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
}

/// A data packet to `to` through `via`, with an opaque payload: a relay
/// never opens what it forwards.
pub fn through(to: Destination, via: Option<[u8; 16]>, hops: u8, payload: &[u8]) -> Vec<u8> {
    let propagation = if via.is_some() {
        Propagation::Transport
    } else {
        Propagation::Broadcast
    };
    Packet {
        flags: Flags {
            context_flag: false,
            propagation,
            destination_type: DestinationType::Single,
            packet_type: PacketType::Data,
        },
        hops,
        transport_id: via,
        destination: to,
        context: 0,
        payload,
    }
    .encode(MTU)
    .unwrap()
}

pub fn parse(bytes: &[u8]) -> Packet<'_> {
    Packet::parse(bytes, MTU).unwrap()
}

/// A line of an end node, a relay (seed 2) and an end node (seed 3) that
/// has registered [`aspect`], once its announce has spread. Returns the
/// line, the far end's inboxes and its destination.
pub fn three() -> (Vec<Engine>, Inboxes, Destination) {
    three_with(AdmissionConfig::default())
}

/// As `three`, with the relay's admission budgets set by the caller.
pub fn three_with(relay: AdmissionConfig) -> (Vec<Engine>, Inboxes, Destination) {
    let (a, _) = node(1, false);
    let (r, _) = node_with(2, true, relay);
    let (mut b, b_inboxes) = node(3, false);
    let to = b.register(&aspect(), NOW);
    let mut line = vec![a, r, b];
    flood(&mut line, NOW);
    flood(&mut line, LATER);
    (line, b_inboxes, to)
}
