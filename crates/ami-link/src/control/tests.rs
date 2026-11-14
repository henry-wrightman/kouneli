//! Keepalives and closes with chosen plaintexts, which only a crafted
//! packet sealed under the link key can carry.

use ami_types::Destination;
use ami_wire::IdentityKeys;

use super::{CONTEXT_KEEPALIVE, CONTEXT_LINK_CLOSE, KEEPALIVE_ANSWER, KEEPALIVE_ASK};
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
fn only_the_right_byte_in_the_right_direction_is_a_keepalive() {
    let (initiator, responder) = pair();
    for bad in [
        &[][..],
        &[KEEPALIVE_ASK, 0][..],
        &[0][..],
        &[KEEPALIVE_ANSWER][..],
    ] {
        let packet = initiator.seal_in(CONTEXT_KEEPALIVE, bad).unwrap();
        assert_eq!(
            responder.take_keepalive(&packet.packet()).err(),
            Some(LinkError::Malformed),
            "{bad:?}"
        );
    }
    let ask = initiator.keepalive().unwrap();
    let answer = responder.take_keepalive(&ask.packet()).unwrap().unwrap();
    assert_eq!(
        responder.decrypt(answer.packet().payload).unwrap(),
        [KEEPALIVE_ANSWER]
    );
    assert_eq!(initiator.take_keepalive(&answer.packet()), Ok(None));
    let wrong = responder
        .seal_in(CONTEXT_KEEPALIVE, &[KEEPALIVE_ASK])
        .unwrap();
    assert_eq!(
        initiator.take_keepalive(&wrong.packet()).err(),
        Some(LinkError::Malformed)
    );
}

#[test]
fn only_the_initiator_asks_and_resends_the_rtt() {
    let (mut initiator, mut responder) = pair();
    assert_eq!(responder.keepalive().err(), Some(LinkError::NotEstablished));
    assert_eq!(
        responder.reseal_rtt().err(),
        Some(LinkError::NotEstablished)
    );
    let ask = initiator.keepalive().unwrap();
    assert_eq!(
        initiator.decrypt(ask.packet().payload).unwrap(),
        [KEEPALIVE_ASK]
    );
    let rtt = initiator.reseal_rtt().unwrap();
    assert_eq!(rtt.packet().payload.len(), 64);
}

#[test]
fn a_close_must_carry_the_links_own_id() {
    let (initiator, responder) = pair();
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
    let (waiting, proof) = respond(&keys, destination, &pending.request(), 0).unwrap();
    let (initiator, _) = pending.accept_proof(&proof.packet(), 0).unwrap();
    let ask = initiator.keepalive().unwrap();
    assert_eq!(
        waiting.take_keepalive(&ask.packet()).err(),
        Some(LinkError::NotEstablished)
    );
    assert_eq!(waiting.keepalive().err(), Some(LinkError::NotEstablished));
}
