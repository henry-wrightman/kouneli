//! The channel's checks that need a chosen sequence number, message type or
//! state, which a sealed packet from a real link can't carry. The channel
//! here is the initiator's, so it accepts the responder's message type.

use kouneli_crypto::TokenKey;
use kouneli_types::Destination;
use kouneli_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

use super::{
    CHANNEL_WINDOW, CHANNEL_WINDOW_MAX, Channel, MAX_TRIES, Outstanding, Role, WINDOW_SPAN,
};
use crate::envelope::{INITIATOR_MESSAGE_TYPE, RESPONDER_MESSAGE_TYPE};
use crate::{Envelope, LinkError, LinkId};

fn envelope(message_type: u16, sequence: u16, message: &[u8]) -> Vec<u8> {
    Envelope {
        message_type,
        sequence,
        message,
    }
    .encode()
    .unwrap()
}

/// A message from the responder, which the initiator accepts.
fn message(sequence: u16) -> Vec<u8> {
    envelope(RESPONDER_MESSAGE_TYPE, sequence, &sequence.to_be_bytes())
}

fn initiator() -> Channel {
    Channel::new(Role::Initiator)
}

fn id() -> LinkId {
    let packet = Packet {
        flags: Flags {
            context_flag: false,
            propagation: Propagation::Broadcast,
            destination_type: DestinationType::Single,
            packet_type: PacketType::LinkRequest,
        },
        hops: 0,
        transport_id: None,
        destination: Destination::from_bytes([1; 16]),
        context: 0,
        payload: &[2; 64],
    };
    LinkId::of_request(&packet)
}

fn key() -> TokenKey {
    TokenKey::from_bytes(&[3; 64])
}

#[test]
fn each_role_sends_its_own_type_and_accepts_only_the_others() {
    assert_eq!(Role::Initiator.sends(), INITIATOR_MESSAGE_TYPE);
    assert_eq!(Role::Responder.sends(), RESPONDER_MESSAGE_TYPE);
    assert_eq!(Role::Initiator.accepts(), RESPONDER_MESSAGE_TYPE);
    assert_eq!(Role::Responder.accepts(), INITIATOR_MESSAGE_TYPE);
    let mut channel = initiator();
    let own = envelope(INITIATOR_MESSAGE_TYPE, 0, b"mine");
    assert_eq!(channel.receive(&own), Err(LinkError::Malformed));
    assert_eq!(channel.receive(&message(0)).unwrap().unwrap().len(), 1);
}

#[test]
fn a_message_beyond_the_window_is_refused() {
    let mut channel = initiator();
    let last = u16::try_from(WINDOW_SPAN - 1).unwrap();
    assert_eq!(
        channel.receive(&message(last + 1)),
        Err(LinkError::Malformed)
    );
    assert_eq!(
        channel.receive(&message(u16::MAX)),
        Err(LinkError::Malformed)
    );
    assert_eq!(channel.receive(&message(last)), Ok(Some(Vec::new())));
    assert_eq!(channel.receive(&message(last)), Ok(None));
    assert_eq!(channel.early.len(), 1);
}

#[test]
fn res_1_early_messages_never_exceed_the_window() {
    let mut channel = initiator();
    for sequence in 1..=u16::try_from(CHANNEL_WINDOW).unwrap() {
        let _ = channel.receive(&message(sequence));
    }
    assert_eq!(channel.early.len(), CHANNEL_WINDOW - 1);
    let delivered = channel.receive(&message(0)).unwrap().unwrap();
    assert_eq!(delivered.len(), CHANNEL_WINDOW);
    assert!(channel.early.is_empty());
    assert_eq!(channel.next_receive, WINDOW_SPAN);
}

#[test]
fn a_duplicate_more_than_a_window_back_is_refused_unproved() {
    let mut channel = Channel {
        next_receive: 20,
        ..initiator()
    };
    assert_eq!(channel.receive(&message(11)), Err(LinkError::Malformed));
    assert_eq!(channel.receive(&message(12)), Ok(None));
    assert_eq!(channel.receive(&message(19)), Ok(None));
}

#[test]
fn another_message_type_or_a_bad_envelope_is_refused() {
    let mut channel = initiator();
    assert_eq!(
        channel.receive(&envelope(RESPONDER_MESSAGE_TYPE + 1, 0, b"x")),
        Err(LinkError::Malformed)
    );
    let mut long = message(0);
    long.push(0);
    assert_eq!(channel.receive(&long), Err(LinkError::Malformed));
    assert_eq!(channel.receive(&[0; 5]), Err(LinkError::Malformed));
    assert_eq!(channel.next_receive, 0);
}

#[test]
fn res_1_the_send_window_spans_sequence_numbers_not_a_count() {
    let mut channel = initiator();
    for _ in 0..CHANNEL_WINDOW {
        channel.send(&key(), id(), b"m", None, 0).unwrap();
    }
    // Every message but the oldest is acknowledged.
    channel.outstanding.retain(|o| o.sequence == 0);
    assert_eq!(
        channel.send(&key(), id(), b"m", None, 0).err(),
        Some(LinkError::WindowFull)
    );
    channel.outstanding.clear();
    assert!(channel.send(&key(), id(), b"m", None, 0).is_ok());
}

#[test]
fn the_last_sequence_number_is_used_and_then_the_link_is_spent() {
    let mut channel = Channel {
        next_send: u32::from(u16::MAX),
        ..initiator()
    };
    assert!(channel.send(&key(), id(), b"last", None, 0).is_ok());
    assert_eq!(
        channel.send(&key(), id(), b"one more", None, 0).err(),
        Some(LinkError::Exhausted)
    );
    assert_eq!(channel.outstanding(), 1);
}

#[test]
fn after_the_last_sequence_number_everything_is_a_duplicate() {
    let mut channel = Channel {
        next_receive: u32::from(u16::MAX),
        ..initiator()
    };
    assert_eq!(
        channel.receive(&message(u16::MAX)).unwrap().unwrap().len(),
        1
    );
    assert_eq!(channel.next_receive, 65_536);
    assert_eq!(channel.receive(&message(u16::MAX)), Ok(None));
    assert_eq!(channel.receive(&message(0)), Err(LinkError::Malformed));
}

fn outstanding(sequence: u32, tries: u8) -> Outstanding {
    Outstanding {
        sequence,
        envelope: message(0),
        hashes: vec![super::Sent::new([0; 32])],
        first_sent_us: 0,
        last_sent_us: 0,
        tries,
        tag: None,
    }
}

#[test]
fn a_failed_poll_records_no_retry() {
    let mut channel = initiator();
    channel.outstanding = vec![outstanding(0, 1), outstanding(1, MAX_TRIES)];
    assert_eq!(
        channel.poll(&key(), id(), 0, 100_000_000).err(),
        Some(LinkError::Unacknowledged)
    );
    for o in &channel.outstanding {
        assert_eq!(o.hashes.len(), 1);
        assert_eq!(o.last_sent_us, 0);
    }
    assert_eq!(channel.outstanding[0].tries, 1);
}

#[test]
fn res_1_a_raised_span_takes_messages_further_ahead_and_only_so_far() {
    let mut channel = initiator();
    channel.set_accept_span(CHANNEL_WINDOW_MAX);
    let last = u16::try_from(CHANNEL_WINDOW_MAX - 1).unwrap();
    assert_eq!(channel.receive(&message(last)), Ok(Some(Vec::new())));
    assert_eq!(
        channel.receive(&message(last + 1)),
        Err(LinkError::Malformed)
    );
    // Never past the most a link allows, nor under the window.
    channel.set_accept_span(1_000);
    assert_eq!(
        channel.accept_span(),
        u32::try_from(CHANNEL_WINDOW_MAX).unwrap()
    );
    channel.set_accept_span(1);
    assert_eq!(channel.accept_span(), WINDOW_SPAN);
}

#[test]
fn after_the_span_narrows_a_late_duplicate_is_still_answered() {
    let mut channel = Channel {
        next_receive: 60,
        ..initiator()
    };
    channel.set_accept_span(CHANNEL_WINDOW_MAX);
    // One held far ahead, whose acknowledgement is then lost.
    assert_eq!(channel.receive(&message(100)), Ok(Some(Vec::new())));
    channel.set_accept_span(CHANNEL_WINDOW);
    // A retry from when the span was wide, whose acknowledgement was lost.
    assert_eq!(channel.receive(&message(10)), Ok(None));
    assert_eq!(channel.receive(&message(68)), Err(LinkError::Malformed));
    // The one held is proved again, narrowed or not.
    assert_eq!(channel.receive(&message(100)), Ok(None));
    channel.set_far(false);
    assert_eq!(channel.receive(&message(100)), Ok(None));
    assert_eq!(channel.receive(&message(69)), Err(LinkError::Malformed));
}

#[test]
fn the_send_window_is_the_peers_limit_or_the_congestion_window_if_less() {
    let mut channel = initiator();
    assert_eq!(channel.window(), WINDOW_SPAN);
    channel.set_send_limit(CHANNEL_WINDOW_MAX);
    // It grows only as acknowledgements come.
    assert_eq!(channel.window(), WINDOW_SPAN);
    channel.congestion = 20;
    for _ in 0..20 {
        channel.send(&key(), id(), b"m", None, 0).unwrap();
    }
    assert_eq!(
        channel.send(&key(), id(), b"m", None, 0).err(),
        Some(LinkError::WindowFull)
    );
    // A retry halves it, never under the window.
    channel.poll(&key(), id(), 0, 10_000_000).unwrap();
    assert_eq!(channel.window(), 10);
    channel.poll(&key(), id(), 0, 100_000_000).unwrap();
    channel.poll(&key(), id(), 0, 1_000_000_000).unwrap();
    assert_eq!(channel.window(), WINDOW_SPAN);
    // And the peer's limit, if lower, wins.
    channel.congestion = 30;
    channel.set_send_limit(12);
    assert_eq!(channel.window(), 12);
}
