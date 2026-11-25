//! Keepalives and closes with chosen plaintexts, which only a crafted
//! packet sealed under the link key can carry.

use kouneli_types::Destination;
use kouneli_wire::IdentityKeys;

use super::{CONTEXT_KEEPALIVE, CONTEXT_LINK_CLOSE, KEEPALIVE_ANSWER, KEEPALIVE_ASK, keepalive};
use crate::{Link, LinkError, PendingLink, respond};

/// An established initiator and responder on one link.
fn pair() -> (Link, Link) {
    let keys = IdentityKeys::generate().unwrap();
    let destination = Destination::from_bytes([7; 16]);
    let mut pending = PendingLink::initiate(destination, &keys.public(), 0).unwrap();
    let (mut responder, proof) = respond(&keys, destination, &pending.request(), 0).unwrap();
    let (initiator, rtt) = pending.accept_proof(&proof.packet(), 0).unwrap();
    responder.accept_rtt(&rtt.packet(), 0).unwrap();
    (initiator, responder)
}

#[test]
fn a_keepalive_is_a_marker_and_a_counter() {
    let (mut initiator, mut responder) = pair();
    let ask = initiator.keepalive().unwrap();
    assert_eq!(
        initiator.decrypt(ask.packet().payload).unwrap(),
        [KEEPALIVE_ASK, 0, 0, 0, 1]
    );
    let answer = responder.take_keepalive(&ask.packet()).unwrap().unwrap();
    assert_eq!(
        responder.decrypt(answer.packet().payload).unwrap(),
        [KEEPALIVE_ANSWER, 0, 0, 0, 1]
    );
    assert_eq!(initiator.take_keepalive(&answer.packet()), Ok(None));
    let second = initiator.keepalive().unwrap();
    assert_eq!(
        initiator.decrypt(second.packet().payload).unwrap(),
        [KEEPALIVE_ASK, 0, 0, 0, 2]
    );
}

#[test]
fn badly_formed_or_misdirected_keepalives_are_refused() {
    let (mut initiator, mut responder) = pair();
    let ask = keepalive(KEEPALIVE_ASK, 1);
    for bad in [
        &[][..],
        &ask[..4],
        &[ask.as_slice(), &[0]].concat()[..],
        &keepalive(0, 1)[..],
    ] {
        let packet = initiator.seal_in(CONTEXT_KEEPALIVE, bad).unwrap();
        assert_eq!(
            responder.take_keepalive(&packet.packet()).err(),
            Some(LinkError::Malformed),
            "{bad:?}"
        );
    }
    let answer = initiator
        .seal_in(CONTEXT_KEEPALIVE, &keepalive(KEEPALIVE_ANSWER, 1))
        .unwrap();
    assert_eq!(
        responder.take_keepalive(&answer.packet()).err(),
        Some(LinkError::Malformed)
    );
    initiator.keepalive().unwrap();
    let reflected = responder.seal_in(CONTEXT_KEEPALIVE, &ask).unwrap();
    assert_eq!(
        initiator.take_keepalive(&reflected.packet()).err(),
        Some(LinkError::Malformed)
    );
}

#[test]
fn a_replayed_ask_is_refused_and_asks_must_rise() {
    let (mut initiator, mut responder) = pair();
    let first = initiator.keepalive().unwrap();
    let second = initiator.keepalive().unwrap();
    assert!(
        responder
            .take_keepalive(&second.packet())
            .unwrap()
            .is_some()
    );
    for stale in [&first, &second] {
        assert_eq!(
            responder.take_keepalive(&stale.packet()).err(),
            Some(LinkError::Malformed)
        );
    }
}

#[test]
fn the_initiator_takes_only_answers_to_asks_not_yet_answered() {
    let (mut initiator, mut responder) = pair();
    let unasked = responder
        .seal_in(CONTEXT_KEEPALIVE, &keepalive(KEEPALIVE_ANSWER, 1))
        .unwrap();
    assert_eq!(
        initiator.take_keepalive(&unasked.packet()).err(),
        Some(LinkError::Malformed)
    );
    let first = initiator.keepalive().unwrap();
    let second = initiator.keepalive().unwrap();
    let first_answer = responder.take_keepalive(&first.packet()).unwrap().unwrap();
    let second_answer = responder.take_keepalive(&second.packet()).unwrap().unwrap();
    assert_eq!(initiator.take_keepalive(&second_answer.packet()), Ok(None));
    for replay in [&first_answer, &second_answer] {
        assert_eq!(
            initiator.take_keepalive(&replay.packet()).err(),
            Some(LinkError::Malformed)
        );
    }
}

#[test]
fn only_the_initiator_asks() {
    let (_, mut responder) = pair();
    assert_eq!(responder.keepalive().err(), Some(LinkError::NotEstablished));
}

#[test]
fn a_close_must_carry_the_links_own_id() {
    let (mut initiator, responder) = pair();
    let close = initiator.close_packet().unwrap();
    assert_eq!(responder.check_close(&close.packet()), Ok(()));
    let mut other = *initiator.id().as_bytes();
    other[0] ^= 1;
    for bad in [&other[..], &[][..], &initiator.id().as_bytes()[..15]] {
        let packet = initiator.seal_in(CONTEXT_LINK_CLOSE, bad).unwrap();
        assert_eq!(
            responder.check_close(&packet.packet()),
            Err(LinkError::Malformed),
            "{bad:?}"
        );
    }
    let keepalive = initiator.keepalive().unwrap();
    assert_eq!(
        responder.check_close(&keepalive.packet()),
        Err(LinkError::Malformed)
    );
}

#[test]
fn a_waiting_responder_neither_takes_nor_sends_keepalives() {
    let keys = IdentityKeys::generate().unwrap();
    let destination = Destination::from_bytes([7; 16]);
    let mut pending = PendingLink::initiate(destination, &keys.public(), 0).unwrap();
    let (mut waiting, proof) = respond(&keys, destination, &pending.request(), 0).unwrap();
    let (mut initiator, _) = pending.accept_proof(&proof.packet(), 0).unwrap();
    let ask = initiator.keepalive().unwrap();
    assert_eq!(
        waiting.take_keepalive(&ask.packet()).err(),
        Some(LinkError::NotEstablished)
    );
    assert_eq!(waiting.keepalive().err(), Some(LinkError::NotEstablished));
}
