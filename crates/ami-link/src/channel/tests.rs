//! The channel's checks that need a chosen sequence number or message type,
//! which a sealed packet from a real link can't carry.

use ami_crypto::TokenKey;
use ami_types::Destination;
use ami_wire::{DestinationType, Flags, Packet, PacketType, Propagation};

use super::{CHANNEL_WINDOW, Channel, WINDOW_SPAN};
use crate::envelope::AMI_MESSAGE_TYPE;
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

fn message(sequence: u16) -> Vec<u8> {
    envelope(AMI_MESSAGE_TYPE, sequence, &sequence.to_be_bytes())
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

#[test]
fn a_message_beyond_the_window_is_refused() {
    let mut channel = Channel::default();
    let last = u16::try_from(WINDOW_SPAN - 1).unwrap();
    assert_eq!(
        channel.receive(&message(last + 1)),
        Err(LinkError::Malformed)
    );
    assert_eq!(
        channel.receive(&message(u16::MAX)),
        Err(LinkError::Malformed)
    );
    assert!(channel.receive(&message(last)).unwrap().is_empty());
    assert_eq!(channel.early.len(), 1);
}

#[test]
fn early_messages_never_exceed_the_window() {
    let mut channel = Channel::default();
    for sequence in 1..=u16::try_from(CHANNEL_WINDOW).unwrap() {
        let _ = channel.receive(&message(sequence));
    }
    assert_eq!(channel.early.len(), CHANNEL_WINDOW - 1);
    let delivered = channel.receive(&message(0)).unwrap();
    assert_eq!(delivered.len(), CHANNEL_WINDOW);
    assert!(channel.early.is_empty());
    assert_eq!(channel.next_receive, WINDOW_SPAN);
}

#[test]
fn another_message_type_or_a_bad_envelope_is_refused() {
    let mut channel = Channel::default();
    assert_eq!(
        channel.receive(&envelope(AMI_MESSAGE_TYPE + 1, 0, b"x")),
        Err(LinkError::Malformed)
    );
    let mut long = message(0);
    long.push(0);
    assert_eq!(channel.receive(&long), Err(LinkError::Malformed));
    assert_eq!(channel.receive(&[0; 5]), Err(LinkError::Malformed));
    assert_eq!(channel.next_receive, 0);
}

#[test]
fn the_last_sequence_number_is_used_and_then_the_link_is_spent() {
    let key = TokenKey::from_bytes(&[3; 64]);
    let mut channel = Channel {
        next_send: u32::from(u16::MAX),
        ..Channel::default()
    };
    assert!(channel.send(&key, id(), b"last", 0).is_ok());
    assert_eq!(
        channel.send(&key, id(), b"one more", 0).err(),
        Some(LinkError::Exhausted)
    );
    assert_eq!(channel.outstanding(), 1);
}

#[test]
fn after_the_last_sequence_number_everything_is_a_duplicate() {
    let mut channel = Channel {
        next_receive: u32::from(u16::MAX),
        ..Channel::default()
    };
    assert_eq!(channel.receive(&message(u16::MAX)).unwrap().len(), 1);
    assert_eq!(channel.next_receive, 65_536);
    for sequence in [0, 1, u16::MAX] {
        assert!(channel.receive(&message(sequence)).unwrap().is_empty());
    }
}
