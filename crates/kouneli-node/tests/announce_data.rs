//! Application data in announces (spec §12, ADR 0018, D124, D125): set for
//! an aspect before or after registering, at most 256 bytes, after Kouneli
//! mode's field when the node offers it, and never on `ami.node`'s own
//! announce; and heard from peers' announces, field stripped, past routing's
//! rate limit.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use bytes::Bytes;
use common::{NOW, aspect, engine, pump};
use kouneli_core::{Announces, Backend, Kouneli, Network};
use kouneli_mode::{Capabilities, field};
use kouneli_node::{ANNOUNCE_INTERVAL, Engine, NodeBackend};
use kouneli_route::{AnnounceOutcome, Medium, Millis, Router, RouterConfig};
use kouneli_types::limits::{ANNOUNCE_DATA_ASPECTS_MAX, ANNOUNCE_DATA_MAX, MTU};
use kouneli_types::{AnnounceDataError, Aspect, Destination, InterfaceId};
use kouneli_wire::{Announce, Packet, PacketType};

/// The announces waiting at `node`: their destination and app data.
fn announces(node: &mut Engine, now: Millis) -> Vec<(Destination, Vec<u8>)> {
    std::iter::from_fn(|| node.next_frame(now))
        .filter_map(|(_, bytes)| {
            let packet = Packet::parse(&bytes, MTU).unwrap();
            (packet.flags.packet_type == PacketType::Announce).then(|| {
                let announce = Announce::parse(&packet).unwrap().verify().unwrap();
                (announce.destination(), announce.app_data().to_vec())
            })
        })
        .collect()
}

fn named(n: usize) -> Aspect {
    Aspect::new(&format!("vectors.data{n}")).unwrap()
}

#[test]
fn data_set_before_registering_goes_in_the_first_announce() {
    let (mut a, _) = engine(1);
    a.set_announce_data(&aspect(), Bytes::from_static(b"binding"), NOW)
        .unwrap();
    let to = a.register(&aspect(), NOW);
    assert_eq!(announces(&mut a, NOW), [(to, b"binding".to_vec())]);
}

#[test]
fn with_kouneli_mode_the_data_follows_the_field_and_not_on_ami_node() {
    let (mut a, _) = engine(1);
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    let node = a.kouneli_node().unwrap();
    let data = vec![0x5A; ANNOUNCE_DATA_MAX];
    a.set_announce_data(&aspect(), Bytes::from(data.clone()), NOW)
        .unwrap();
    let to = a.register(&aspect(), NOW);
    let mut opened = field(Capabilities::GROUPS).to_vec();
    opened.extend_from_slice(&data);
    let sent = announces(&mut a, NOW);
    assert!(
        sent.contains(&(to, opened)),
        "256 bytes fit after the field"
    );
    let own: Vec<_> = sent.iter().filter(|(d, _)| *d == node).collect();
    assert_eq!(own, [&(node, field(Capabilities::GROUPS).to_vec())]);
}

#[test]
fn a_new_interface_gets_the_data_and_it_leads_once_kouneli_mode_is_off() {
    let (mut a, _) = engine(1);
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.set_announce_data(&aspect(), Bytes::from_static(b"binding"), NOW)
        .unwrap();
    let to = a.register(&aspect(), NOW);
    announces(&mut a, NOW);
    assert!(a.open_interface(InterfaceId::new(2), 10_000_000, false, NOW));
    let mut opened = field(Capabilities::GROUPS).to_vec();
    opened.extend_from_slice(b"binding");
    assert!(announces(&mut a, NOW).contains(&(to, opened)));
    a.set_kouneli_mode(Capabilities::NONE, NOW);
    let later = Millis(NOW.0 + ANNOUNCE_INTERVAL.0);
    a.tick(later);
    let sent = announces(&mut a, later);
    assert!(sent.contains(&(to, b"binding".to_vec())), "{sent:?}");
}

#[test]
fn later_announces_carry_a_change_and_empty_clears() {
    let (mut a, _) = engine(1);
    let to = a.register(&aspect(), NOW);
    a.set_announce_data(&aspect(), Bytes::from_static(b"new"), NOW)
        .unwrap();
    announces(&mut a, NOW);
    let later = Millis(NOW.0 + ANNOUNCE_INTERVAL.0);
    a.tick(later);
    assert_eq!(announces(&mut a, later), [(to, b"new".to_vec())]);
    a.set_announce_data(&aspect(), Bytes::new(), later).unwrap();
    announces(&mut a, later);
    let last = Millis(later.0 + ANNOUNCE_INTERVAL.0);
    a.tick(last);
    assert_eq!(announces(&mut a, last), [(to, Vec::new())]);
}

#[test]
fn data_too_large_or_opening_like_the_field_is_refused_not_cut() {
    let (mut a, _) = engine(1);
    let over = Bytes::from(vec![1; ANNOUNCE_DATA_MAX + 1]);
    let max = ANNOUNCE_DATA_MAX;
    assert_eq!(
        a.set_announce_data(&aspect(), over, NOW),
        Err(AnnounceDataError::TooLarge { max })
    );
    let magic = Bytes::from_static(&[0x00, b'a', b'm', b'i', 7]);
    assert_eq!(
        a.set_announce_data(&aspect(), magic, NOW),
        Err(AnnounceDataError::Reserved)
    );
    let partial = Bytes::from_static(&[0x00, b'a', b'm', 7]);
    assert_eq!(a.set_announce_data(&aspect(), partial, NOW), Ok(()));
    let node = Aspect::new(kouneli_mode::NODE_ASPECT).unwrap();
    assert_eq!(
        a.set_announce_data(&node, Bytes::from_static(b"x"), NOW),
        Err(AnnounceDataError::ReservedAspect)
    );
}

#[test]
fn refusals_come_in_the_order_d124_gives() {
    let (mut a, _) = engine(1);
    let node = Aspect::new(kouneli_mode::NODE_ASPECT).unwrap();
    let mut magic_over = vec![0x00, b'a', b'm', b'i'];
    magic_over.resize(300, 1);
    let magic_over = Bytes::from(magic_over);
    let refused = a.set_announce_data(&node, magic_over.clone(), NOW);
    assert_eq!(refused, Err(AnnounceDataError::ReservedAspect));
    let refused = a.set_announce_data(&aspect(), magic_over, NOW);
    let max = ANNOUNCE_DATA_MAX;
    assert_eq!(refused, Err(AnnounceDataError::TooLarge { max }));
    for n in 0..ANNOUNCE_DATA_ASPECTS_MAX {
        a.set_announce_data(&named(n), Bytes::from_static(b"x"), NOW)
            .unwrap();
    }
    let magic = Bytes::from_static(&[0x00, b'a', b'm', b'i']);
    let extra = named(ANNOUNCE_DATA_ASPECTS_MAX);
    let refused = a.set_announce_data(&extra, magic, NOW);
    assert_eq!(refused, Err(AnnounceDataError::Reserved));
}

#[test]
fn data_is_held_for_at_most_16_aspects() {
    let (mut a, _) = engine(1);
    let data = || Bytes::from_static(b"x");
    for n in 0..ANNOUNCE_DATA_ASPECTS_MAX {
        a.set_announce_data(&named(n), data(), NOW).unwrap();
    }
    let extra = named(ANNOUNCE_DATA_ASPECTS_MAX);
    assert_eq!(
        a.set_announce_data(&extra, data(), NOW),
        Err(AnnounceDataError::TooManyAspects)
    );
    assert_eq!(
        a.set_announce_data(&named(0), data(), NOW),
        Ok(()),
        "replaced"
    );
    a.set_announce_data(&named(0), Bytes::new(), NOW).unwrap();
    assert_eq!(
        a.set_announce_data(&extra, data(), NOW),
        Ok(()),
        "room again"
    );
    assert_eq!(
        a.set_announce_data(&named(0), Bytes::new(), NOW),
        Ok(()),
        "clearing needs no room"
    );
}

#[test]
fn a_peer_still_reads_kouneli_modes_field_when_data_follows_it() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(2);
    b.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.set_announce_data(&aspect(), Bytes::from(vec![0xC1; ANNOUNCE_DATA_MAX]), NOW)
        .unwrap();
    a.register(&aspect(), NOW);
    pump(&mut a, &mut b);
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::GROUPS);
}

/// `bytes`, an announce, with its first 32 bytes of app data moved in front
/// of the signature as a ratchet: the second reading D19 lets a relay make,
/// which verifies too.
fn promoted(bytes: &[u8]) -> Vec<u8> {
    let packet = Packet::parse(bytes, MTU).unwrap();
    let p = packet.payload;
    let payload = [&p[..84], &p[148..180], &p[84..148], &p[180..]].concat();
    let mut flags = packet.flags;
    flags.context_flag = true;
    let moved = Packet {
        flags,
        payload: &payload,
        ..packet
    };
    let encoded = moved.encode(MTU).unwrap();
    let check = Packet::parse(&encoded, MTU).unwrap();
    let announce = Announce::parse(&check).unwrap().verify().unwrap();
    assert!(
        announce.ratchet().is_some(),
        "a ratchet now, and still valid"
    );
    encoded
}

#[test]
fn a_relay_moving_the_field_into_a_ratchet_doesnt_hide_it() {
    let (mut a, _) = engine(1);
    let (mut b, _) = engine(2);
    b.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    while a.next_frame(NOW).is_some() {}
    a.set_announce_data(&aspect(), Bytes::from(vec![9; 64]), NOW)
        .unwrap();
    a.register(&aspect(), NOW);
    let (_, frame) = a.next_frame(NOW).unwrap();
    b.receive(common::LINK, &promoted(&frame), NOW);
    assert_eq!(b.peer_capabilities(&a.identity()), Capabilities::GROUPS);
}

#[test]
fn the_backend_hands_announce_data_to_its_engine() {
    let (a, _) = engine(1);
    let backend = NodeBackend::new(a, || NOW);
    let set = backend.set_announce_data(&aspect(), Bytes::from_static(b"binding"));
    assert_eq!(set, Ok(()));
    let to = backend.register(&aspect());
    assert_eq!(
        announces(&mut backend.engine(), NOW),
        [(to, b"binding".to_vec())]
    );
}

/// What `stream` holds, as (destination, emission time, data), drained.
fn heard(stream: &Announces) -> Vec<(Destination, u64, Vec<u8>)> {
    std::iter::from_fn(|| stream.try_recv())
        .map(|heard| (heard.destination, heard.emission_time, heard.data.to_vec()))
        .collect()
}

/// The frames `node` has waiting, whatever their interface.
fn frames(node: &mut Engine) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| node.next_frame(NOW))
        .map(|(_, frame)| frame)
        .collect()
}

fn receive_all(node: &mut Engine, frames: &[Vec<u8>]) {
    for frame in frames {
        node.receive(common::LINK, frame, NOW);
    }
}

#[test]
fn a_peers_announce_reaches_the_stream_without_kouneli_modes_field() {
    let (mut a, _) = engine(1);
    let (mut b, inboxes) = engine(2);
    let stream = inboxes.announces(&aspect()).unwrap();
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    a.set_announce_data(&aspect(), Bytes::from_static(b"binding"), NOW)
        .unwrap();
    let to = a.register(&aspect(), NOW);
    b.register(&aspect(), NOW);
    let own = frames(&mut b);
    receive_all(&mut b, &own);
    receive_all(&mut b, &frames(&mut a));
    let got = stream.try_recv().unwrap();
    assert_eq!((got.destination, got.identity), (to, a.identity()));
    assert_eq!(got.data.as_ref(), b"binding");
    assert!(got.emission_time > 0);
    assert!(stream.try_recv().is_none(), "not ami.node's, nor b's own");
}

#[test]
fn every_newer_announce_comes_even_past_routings_rate_limit() {
    let (mut a, _) = engine(1);
    let (mut b, inboxes) = engine(2);
    let stream = inboxes.announces(&aspect()).unwrap();
    let to = a.register(&aspect(), NOW);
    let mut sent = frames(&mut a);
    receive_all(&mut b, &sent);
    let mut times = vec![heard(&stream)[0].1];
    // Each new interface gets a fresh announce: 8 in all, past the burst
    // of 5 routing allows one identity.
    for id in 2..=8 {
        assert!(a.open_interface(InterfaceId::new(id), 10_000_000, false, NOW));
        let fresh = frames(&mut a);
        receive_all(&mut b, &fresh);
        sent.extend(fresh);
        let got = heard(&stream);
        assert_eq!(got.len(), 1, "interface {id}");
        assert_eq!(got[0].0, to);
        times.push(got[0].1);
    }
    assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
    assert!(routing_limits(&sent), "routing refused some of them");
}

/// Whether routing with the defaults, fed `frames`, refuses any for its
/// rate.
fn routing_limits(frames: &[Vec<u8>]) -> bool {
    let mut router = Router::new(RouterConfig::default()).unwrap();
    assert!(router.open_interface(common::LINK, 10_000_000, Medium::PointToPoint, NOW));
    frames.iter().any(|frame| {
        let packet = Packet::parse(frame, MTU).unwrap();
        let announce = Announce::parse(&packet).unwrap().verify().unwrap();
        router.on_announce(&announce, common::LINK, NOW) == AnnounceOutcome::RateLimited
    })
}

#[test]
fn a_copy_or_an_older_announce_never_comes_twice() {
    let (mut a, _) = engine(1);
    let (mut b, inboxes) = engine(2);
    let stream = inboxes.announces(&aspect()).unwrap();
    a.register(&aspect(), NOW);
    let older = frames(&mut a);
    assert!(a.open_interface(InterfaceId::new(2), 10_000_000, false, NOW));
    let newer = frames(&mut a);
    receive_all(&mut b, &newer);
    assert_eq!(heard(&stream).len(), 1);
    receive_all(&mut b, &older);
    receive_all(&mut b, &newer);
    assert_eq!(heard(&stream), []);
}

#[test]
fn a_relay_moving_data_into_a_ratchet_doesnt_change_what_is_heard() {
    let (mut a, _) = engine(1);
    let (mut b, inboxes) = engine(2);
    let stream = inboxes.announces(&aspect()).unwrap();
    a.set_kouneli_mode(Capabilities::GROUPS, NOW);
    while a.next_frame(NOW).is_some() {}
    a.set_announce_data(&aspect(), Bytes::from(vec![9; 64]), NOW)
        .unwrap();
    a.register(&aspect(), NOW);
    let (_, frame) = a.next_frame(NOW).unwrap();
    b.receive(common::LINK, &promoted(&frame), NOW);
    let got = heard(&stream);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].2, vec![9; 64]);
    b.receive(common::LINK, &frame, NOW);
    assert_eq!(heard(&stream), [], "the same announce, read the other way");
}

#[test]
fn a_node_refuses_a_stream_for_ami_node() {
    let (a, inboxes) = engine(1);
    let ami = Kouneli::new(NodeBackend::new(a, || NOW), inboxes);
    let node = Aspect::new(kouneli_mode::NODE_ASPECT).unwrap();
    let refused = ami.announces(&node).err();
    assert_eq!(refused, Some(AnnounceDataError::ReservedAspect));
    assert!(ami.announces(&aspect()).is_ok());
}
