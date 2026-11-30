//! Interface access codes against the reference's own frames (ADR 0017
//! decision 5, ADR 0004): every frame it took opens with its receiver's
//! settings and seals back to the same bytes, and every frame it dropped is
//! refused for the same reason. The outcomes come from what the reference
//! was seen to do, not from any reading of a code.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_types::limits::MTU;
use kouneli_wire::{AccessCode, AccessCodeError, AccessError, Packet, ParseError};

const FIXTURE: &str = include_str!("fixtures/access-codes.txt");

/// One captured frame: what the receiver did, both sides' settings, the bytes.
struct Frame<'a> {
    outcome: &'a str,
    sender: &'a str,
    receiver: &'a str,
    bytes: Vec<u8>,
}

fn frames() -> impl Iterator<Item = Frame<'static>> {
    FIXTURE
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            Frame {
                outcome: fields[0],
                sender: fields[1],
                receiver: fields[2],
                bytes: hex(fields[3]),
            }
        })
}

fn hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// The access code `SIZE:NAME:PASSPHRASE` gives, or `None` for size 0.
fn code(settings: &str) -> Option<AccessCode> {
    let fields: Vec<&str> = settings.split(':').collect();
    let size: usize = fields[0].parse().unwrap();
    let given = |value| (value != "-").then_some(value);
    (size > 0).then(|| AccessCode::new(given(fields[1]), given(fields[2]), size).unwrap())
}

#[test]
fn every_coded_frame_the_reference_took_opens_and_seals_back_byte_for_byte() {
    let (mut checked, mut announces) = (0, 0);
    for frame in frames().filter(|f| f.outcome == "accept" && !f.sender.starts_with("0:")) {
        let receiver = code(frame.receiver).unwrap();
        let packet = receiver.open(&frame.bytes).unwrap();
        assert_eq!(packet.len(), frame.bytes.len() - receiver.code_len());
        let sender = code(frame.sender).unwrap();
        assert_eq!(sender.seal(&packet).unwrap(), frame.bytes);
        checked += 1;
        // Unmasked, an announce parses as one.
        if packet[0] & 0x03 == 0x01 {
            assert!(Packet::parse(&packet, MTU).is_ok(), "{packet:02x?}");
            announces += 1;
        }
    }
    assert_eq!((checked, announces), (45, 18));
}

#[test]
fn every_frame_the_reference_dropped_is_refused_for_the_same_reason() {
    let mut counts = [0; 3];
    for frame in frames().filter(|f| f.outcome != "accept") {
        match frame.outcome {
            "invalid" => {
                let receiver = code(frame.receiver).unwrap();
                assert_eq!(receiver.open(&frame.bytes), Err(AccessError::Invalid));
                counts[0] += 1;
            }
            "missing" => {
                let receiver = code(frame.receiver).unwrap();
                assert_eq!(receiver.open(&frame.bytes), Err(AccessError::MissingFlag));
                counts[1] += 1;
            }
            "unexpected" => {
                assert!(code(frame.receiver).is_none());
                let parsed = Packet::parse(&frame.bytes, MTU);
                assert_eq!(parsed.err(), Some(ParseError::UnsupportedFlags));
                counts[2] += 1;
            }
            other => panic!("unknown outcome {other}"),
        }
    }
    assert_eq!(counts, [9, 3, 3]);
}

#[test]
fn settings_are_refused_rather_than_guessed() {
    use AccessCodeError::{Empty, NoSetting, Size};
    let refused = [
        (None, None, 16, NoSetting),
        (Some(""), Some("s"), 16, Empty),
        (Some("n"), Some(""), 16, Empty),
        (Some("None"), Some("s"), 16, Empty),
        (Some("n"), Some("None"), 16, Empty),
        (Some("n"), None, 0, Size),
        (Some("n"), None, 65, Size),
    ];
    for (name, passphrase, size, error) in refused {
        assert_eq!(AccessCode::new(name, passphrase, size).err(), Some(error));
    }
    for size in [1, 64] {
        assert_eq!(
            AccessCode::new(Some("n"), None, size).unwrap().code_len(),
            size
        );
    }
}

/// A packet of `len` bytes, its flags byte clear of the access code bit.
fn packet(len: usize) -> Vec<u8> {
    let mut packet: Vec<u8> = (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect();
    if let Some(first) = packet.first_mut() {
        *first = 0x01;
    }
    packet
}

#[test]
fn a_name_alone_and_a_passphrase_alone_with_the_same_text_are_one_network() {
    let name = AccessCode::new(Some("zone"), None, 16).unwrap();
    let passphrase = AccessCode::new(None, Some("zone"), 16).unwrap();
    let both = AccessCode::new(Some("zone"), Some("zone"), 16).unwrap();
    let sealed = name.seal(&packet(60)).unwrap();
    assert_eq!(passphrase.open(&sealed).unwrap(), packet(60));
    assert_eq!(both.open(&sealed), Err(AccessError::Invalid));
}

#[test]
fn every_size_round_trips_up_to_the_mtu() {
    for size in 1..=64 {
        let code = AccessCode::new(Some("n"), Some("p"), size).unwrap();
        for len in [3, 19, 83, 500] {
            let sealed = code.seal(&packet(len)).unwrap();
            assert_eq!(sealed.len(), len + size);
            assert_ne!(sealed[0] & 0x80, 0);
            assert_eq!(code.open(&sealed).unwrap(), packet(len), "{size} {len}");
        }
    }
}

#[test]
fn opening_refuses_what_the_reference_drops() {
    let code = AccessCode::new(Some("n"), None, 8).unwrap();
    let sealed = code.seal(&packet(40)).unwrap();
    assert_eq!(code.open(&[0x80, 0]), Err(AccessError::Short));
    assert_eq!(
        code.open(&sealed[..10]),
        Err(AccessError::Short),
        "nothing after the code"
    );
    let mut plain = sealed.clone();
    plain[0] &= 0x7f;
    assert_eq!(code.open(&plain), Err(AccessError::MissingFlag));
    for at in [0, 1, 2, 9, 10, 47] {
        let mut changed = sealed.clone();
        changed[at] ^= if at == 0 { 0x01 } else { 0x80 };
        assert_eq!(code.open(&changed), Err(AccessError::Invalid), "byte {at}");
    }
    let mut long = vec![0x80; 500 + 8 + 1];
    long[1] = 0;
    assert_eq!(code.open(&long), Err(AccessError::TooLong));
}

#[test]
fn sealing_refuses_packets_the_reference_never_sends() {
    let code = AccessCode::new(Some("n"), None, 8).unwrap();
    assert_eq!(code.seal(&[0, 0]), Err(AccessError::Short));
    assert_eq!(code.seal(&packet(501)), Err(AccessError::TooLong));
    let mut flagged = packet(40);
    flagged[0] |= 0x80;
    assert_eq!(code.seal(&flagged), Err(AccessError::Flagged));
}

#[test]
fn errors_say_what_went_wrong() {
    assert_eq!(
        AccessError::Invalid.to_string(),
        "the access code doesn't check"
    );
    assert_eq!(
        AccessError::Short.to_string(),
        "too short for an access code"
    );
}

#[test]
fn debug_shows_the_size_and_no_key() {
    let code = AccessCode::new(Some("n"), Some("secret"), 8).unwrap();
    let shown = format!("{code:?}");
    assert!(shown.contains('8') && !shown.contains("secret"), "{shown}");
}
