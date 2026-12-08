//! The key message and the key-accepted message (ADR 0016, D87): their
//! layout, their signatures, and what refuses them.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_mode::{
    GroupKey, KEY_ACCEPTED, KEY_MESSAGE, KeyAccepted, KeyMessage, MessageError, MessageKind,
};
use kouneli_types::{Aspect, GroupId, IdentityHash};
use kouneli_wire::{IdentityKeys, NameHash, destination_hash};

fn name() -> NameHash {
    NameHash::of(&Aspect::new("ithrane.zone").unwrap())
}

fn key_message(sender: &IdentityKeys, recipient: IdentityHash) -> KeyMessage {
    KeyMessage {
        group: GroupId::from_bytes([7; 16]),
        key: GroupKey::generate().unwrap(),
        recipient,
        counter: 1_794_928_956,
        sequence: 0x0504_0302_0100_0908,
        sender: sender.public(),
        name: name(),
    }
}

#[test]
fn version_1_defines_the_key_and_key_accepted_types() {
    assert_eq!((KEY_MESSAGE.byte(), KEY_ACCEPTED.byte()), (1, 2));
    assert!(KEY_MESSAGE.is_known() && KEY_ACCEPTED.is_known());
    assert!(!MessageKind::from_byte(3).is_known());
}

#[test]
fn a_key_message_opens_as_it_was_written() {
    let sender = IdentityKeys::generate().unwrap();
    let recipient = IdentityKeys::generate().unwrap().public().hash();
    let message = key_message(&sender, recipient);
    let bytes = message.encode(&sender);
    assert_eq!(bytes.len(), KeyMessage::LEN);
    assert_eq!(KeyMessage::LEN, 260);
    assert_eq!(&bytes[..2], &[1, KEY_MESSAGE.byte()]);
    let opened = KeyMessage::open(&bytes).unwrap();
    assert_eq!(opened, message);
    let expected = destination_hash(&name(), &sender.public().hash());
    assert_eq!(opened.sender_destination(), expected);
}

#[test]
fn a_key_message_with_any_byte_changed_is_refused_or_reads_otherwise() {
    let sender = IdentityKeys::generate().unwrap();
    let message = key_message(&sender, IdentityHash::from_bytes([1; 16]));
    let bytes = message.encode(&sender);
    for i in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[i] ^= 0x01;
        assert!(
            KeyMessage::open(&changed).is_err(),
            "byte {i} changed still opened"
        );
    }
}

#[test]
fn a_key_message_signed_by_another_identity_or_the_wrong_length_is_refused() {
    let sender = IdentityKeys::generate().unwrap();
    let other = IdentityKeys::generate().unwrap();
    let message = key_message(&sender, IdentityHash::from_bytes([1; 16]));
    assert_eq!(
        KeyMessage::open(&message.encode(&other)),
        Err(MessageError::Signature)
    );
    let bytes = message.encode(&sender);
    assert_eq!(KeyMessage::open(&bytes[..259]), Err(MessageError::Length));
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(KeyMessage::open(&longer), Err(MessageError::Length));
    let accepted = KeyAccepted {
        group: message.group,
        key_id: message.key.id(),
        sequence: message.sequence,
        sender: sender.public().hash(),
        member: other.public(),
        name: name(),
    };
    let wrong_kind = accepted.encode(&other);
    assert_eq!(KeyMessage::open(&wrong_kind), Err(MessageError::Kind));
    assert_eq!(KeyAccepted::open(&bytes), Err(MessageError::Kind));
}

#[test]
fn a_check_on_the_fields_runs_before_the_signature_and_can_refuse() {
    let sender = IdentityKeys::generate().unwrap();
    let message = key_message(&sender, IdentityHash::from_bytes([1; 16]));
    let mut bytes = message.encode(&sender);
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    let seen = |k: &KeyMessage| *k == message;
    assert_eq!(
        KeyMessage::open_if(&bytes, |_| false),
        Err(MessageError::Refused)
    );
    assert_eq!(
        KeyMessage::open_if(&bytes, seen),
        Err(MessageError::Signature)
    );
    let accepted = KeyAccepted {
        group: message.group,
        key_id: message.key.id(),
        sequence: 3,
        sender: sender.public().hash(),
        member: sender.public(),
        name: name(),
    };
    let bytes = accepted.encode(&sender);
    assert_eq!(
        KeyAccepted::open_if(&bytes, |_| false),
        Err(MessageError::Refused)
    );
    assert_eq!(
        KeyAccepted::open_if(&bytes, |a| *a == accepted),
        Ok(accepted)
    );
}

#[test]
fn a_key_accepted_message_opens_as_written_and_is_bound_to_the_keys_sender() {
    let member = IdentityKeys::generate().unwrap();
    let accepted = KeyAccepted {
        group: GroupId::from_bytes([7; 16]),
        key_id: [9; 8],
        sequence: 6,
        sender: IdentityHash::from_bytes([3; 16]),
        member: member.public(),
        name: name(),
    };
    let bytes = accepted.encode(&member);
    assert_eq!((bytes.len(), KeyAccepted::LEN), (188, 188));
    assert_eq!(&bytes[..2], &[1, KEY_ACCEPTED.byte()]);
    let opened = KeyAccepted::open(&bytes).unwrap();
    assert_eq!(opened, accepted);
    assert_eq!(
        opened.member_destination(),
        destination_hash(&name(), &member.public().hash())
    );
    for i in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[i] ^= 0x01;
        assert!(
            KeyAccepted::open(&changed).is_err(),
            "byte {i} changed still opened"
        );
    }
}

#[test]
fn a_group_keys_debug_form_never_shows_the_key() {
    let key = GroupKey::from_parts([1; 8], [0xab; 64]);
    let shown = format!("{key:?}");
    assert!(
        !shown.contains("ab, ab") && !shown.contains("171"),
        "{shown}"
    );
    assert!(shown.contains("[1, 1, 1, 1, 1, 1, 1, 1]"), "{shown}");
    assert_eq!((key.id(), key.secret()), ([1; 8], &[0xab; 64]));
}

#[test]
fn two_group_keys_are_equal_only_with_the_same_id_and_secret() {
    let key = GroupKey::from_parts([1; 8], [2; 64]);
    assert_eq!(key, GroupKey::from_parts([1; 8], [2; 64]));
    assert_ne!(key, GroupKey::from_parts([0; 8], [2; 64]));
    let mut secret = [2; 64];
    secret[63] = 3;
    assert_ne!(key, GroupKey::from_parts([1; 8], secret));
}
