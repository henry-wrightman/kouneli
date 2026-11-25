//! The RNode host protocol (ADR 0005, decision register D55): KISS framing,
//! Kouneli's commands, and strict parsing of what the device sends. Known answers
//! are bytes the pinned reference wrote in the ADR 0005 captures.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_iface::rnode::{
    Command, DeviceFrame, RnodeError, encode_command, encode_packet, parse,
};
use kouneli_iface::{FrameDecoder, Framing};
use kouneli_types::limits::MTU;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i.saturating_add(2)).unwrap(), 16).unwrap())
        .collect()
}

fn kiss() -> FrameDecoder {
    FrameDecoder::with_framing(Framing::Kiss, MTU + 1)
}

/// An announce the reference sent, with both escapes (ADR 0005).
const ANNOUNCE_FRAME: &str = "c0000100d148bd21cd5998a7e67803df74c4e16700f90dbc78cc074a756198e1221e75a9ea253553485805ea3240862e3fc8f72b74dbdc9e7fd727fa00b45c4fb4b233e11206e2d3f11309689684e2dd8836480e9372297b4c937c31a0bdb46eb1719f5b19006afbb5313d9ee55ce6451c928b73a940b01c0a760e1067ec95c1c5bea5f29638f83893f95b59dbdd0b51a049701786bc5900571f7770d751f30ad870a8294d77be7e75280bc0";

#[test]
fn kouneli_writes_the_settings_as_the_reference_does() {
    for (command, expected) in [
        (Command::Detect, "c00873c0"),
        (Command::Frequency(869_525_000), "c00133d3e608c0"),
        (Command::Bandwidth(125_000), "c0020001e848c0"),
        (Command::TxPower(0), "c00300c0"),
        (Command::SpreadingFactor(8), "c00408c0"),
        (Command::CodingRate(5), "c00505c0"),
        (Command::RadioState(true), "c00601c0"),
    ] {
        assert_eq!(encode_command(command), hex(expected), "{command:?}");
    }
}

#[test]
fn a_captured_data_frame_reads_back_as_its_packet() {
    let frame = hex(ANNOUNCE_FRAME);
    let mut decoder = kiss();
    let frames = decoder.push(&frame);
    assert_eq!(frames.len(), 1);
    let DeviceFrame::Packet(packet) = parse(&frames[0]).unwrap() else {
        panic!("not a packet");
    };
    assert_eq!(packet.len(), 167, "a minimal announce");
    assert_eq!(packet[0], 0x01, "announce flags");
    assert_eq!(
        encode_packet(packet).unwrap(),
        frame,
        "escaped the same way"
    );
}

#[test]
fn the_device_answers_parse_to_what_they_confirm() {
    let mut decoder = kiss();
    let stream = hex("c00846c0c00133d3e608c0c0020001e848c0c00300c0c00408c0c00505c0c00601c0");
    let frames = decoder.push(&stream);
    let parsed: Vec<_> = frames.iter().map(|frame| parse(frame).unwrap()).collect();
    let settings = [
        Command::Frequency(869_525_000),
        Command::Bandwidth(125_000),
        Command::TxPower(0),
        Command::SpreadingFactor(8),
        Command::CodingRate(5),
        Command::RadioState(true),
    ];
    assert_eq!(parsed[0], DeviceFrame::Detected);
    assert_eq!(&parsed[1..], settings.map(DeviceFrame::Setting));
}

#[test]
fn malformed_device_frames_are_refused() {
    for (frame, error) in [
        ("0847", RnodeError::NotAnRnode),
        ("08", RnodeError::Length { command: 0x08 }),
        ("0133d3e6", RnodeError::Length { command: 0x01 }),
        ("020001e84800", RnodeError::Length { command: 0x02 }),
        ("0300ff", RnodeError::Length { command: 0x03 }),
        ("0602", RnodeError::Value { command: 0x06 }),
        ("060100", RnodeError::Length { command: 0x06 }),
        ("00", RnodeError::Length { command: 0x00 }),
        ("", RnodeError::Empty),
    ] {
        assert_eq!(parse(&hex(frame)), Err(error), "{frame}");
    }
}

#[test]
fn other_commands_from_the_device_are_named_not_trusted() {
    // What a device sends unprompted is for hardware to show (ADR 0005).
    assert_eq!(
        parse(&hex("23ff01")),
        Ok(DeviceFrame::Other { command: 0x23 })
    );
}

#[test]
fn a_packet_too_large_for_one_frame_is_refused() {
    assert!(encode_packet(&[0x55; MTU]).is_ok());
    assert_eq!(encode_packet(&[0x55; MTU + 1]), Err(RnodeError::TooLarge));
    assert_eq!(encode_packet(&[]), Err(RnodeError::Length { command: 0 }));
    let mut largest = vec![0x00];
    largest.extend([0x55; MTU]);
    assert!(matches!(parse(&largest), Ok(DeviceFrame::Packet(p)) if p.len() == MTU));
    largest.push(0x55);
    assert_eq!(parse(&largest), Err(RnodeError::TooLarge));
}

#[test]
fn kiss_frames_are_bounded_and_bad_escapes_dropped() {
    let mut decoder = kiss();
    // Noise before the first flag, an empty frame, a bad escape, an
    // oversized frame, then a good one.
    let mut stream = hex("1234c0c0c0db01c0");
    stream.push(0xC0);
    stream.extend([0x00; MTU + 2]);
    stream.extend(hex("c0c00601c0"));
    let frames = decoder.push(&stream);
    assert_eq!(frames, [hex("0601")]);
    assert_eq!(decoder.dropped(), 2);
    assert_eq!(decoder.max_len(), MTU + 1);
    // Exactly MTU + 1 bytes is kept; one more is dropped.
    for (len, kept) in [(MTU + 1, 1), (MTU + 2, 0)] {
        let frame = Framing::Kiss.encode(&vec![0x00; len]);
        assert_eq!(kiss().push(&frame).len(), kept, "{len} bytes");
    }
}

#[test]
fn both_framings_escape_their_flag_and_escape_bytes() {
    assert_eq!(Framing::Hdlc.encode(&[0x7E, 0x7D]), hex("7e7d5e7d5d7e"));
    assert_eq!(Framing::Kiss.encode(&[0xC0, 0xDB]), hex("c0dbdcdbddc0"));
}

#[test]
fn a_radio_reported_off_parses_and_errors_say_what_went_wrong() {
    let off = DeviceFrame::Setting(Command::RadioState(false));
    assert_eq!(parse(&hex("0600")), Ok(off));
    let text = RnodeError::Length { command: 0x01 }.to_string();
    assert!(text.contains("0x01") && text.contains("length"), "{text}");
}
