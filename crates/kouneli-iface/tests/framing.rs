//! TCP stream framing (decision register D27): HDLC-style flags and escapes,
//! decoded strictly and never holding more than one packet (invariants
//! WIRE-1, RES-1).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use kouneli_iface::{FrameDecoder, encode_frame};
use kouneli_types::limits::MTU;
use kouneli_wire::{ACCESS_CODE_MAX, HEADER_1_LEN};

fn packet(len: usize) -> Vec<u8> {
    (0..len).map(|i| i.to_le_bytes()[0]).collect()
}

#[test]
fn a_frame_is_flags_around_the_escaped_packet() {
    let encoded = encode_frame(&[1, 0x7E, 2, 0x7D, 3]);
    assert_eq!(encoded, [0x7E, 1, 0x7D, 0x5E, 2, 0x7D, 0x5D, 3, 0x7E]);
}

#[test]
fn frames_round_trip_whatever_their_bytes() {
    let mut decoder = FrameDecoder::new(MTU);
    for len in [HEADER_1_LEN, 100, MTU] {
        let mut p = packet(len);
        p[0] = 0x7E;
        p[len - 1] = 0x7D;
        assert_eq!(decoder.push(&encode_frame(&p)), [p], "{len}");
    }
    let all_flags = vec![0x7E; MTU];
    assert_eq!(decoder.push(&encode_frame(&all_flags)), [all_flags]);
    assert_eq!(decoder.dropped(), 0);
}

#[test]
fn frames_split_across_reads_are_joined() {
    let mut decoder = FrameDecoder::new(MTU);
    let p = packet(60);
    let encoded = encode_frame(&p);
    let mut out = Vec::new();
    for byte in &encoded {
        out.extend(decoder.push(&[*byte]));
    }
    assert_eq!(out, [p]);
}

#[test]
fn escapes_split_across_reads_decode_as_one_read_would() {
    let mut p = packet(40);
    for i in [0, 7, 8, 20, 39] {
        p[i] = if i % 2 == 0 { 0x7E } else { 0x7D };
    }
    let mut bad = vec![0x7E];
    bad.extend(packet(30));
    bad.extend([0x7D, 0x41, 1, 2, 0x7E]);
    let stream = [&encode_frame(&p)[..], &bad, &encode_frame(&p)].concat();
    let mut whole = FrameDecoder::new(MTU);
    let expected = whole.push(&stream);
    assert_eq!(expected, [p.clone(), p]);
    for step in [1, 2, 3, 7] {
        let mut split = FrameDecoder::new(MTU);
        let mut got = Vec::new();
        for read in stream.chunks(step) {
            got.extend(split.push(read));
        }
        assert_eq!(got, expected, "{step}");
        assert_eq!(split.dropped(), whole.dropped(), "{step}");
    }
    assert_eq!(whole.dropped(), 1);
}

#[test]
fn several_frames_in_one_read_all_arrive() {
    let mut decoder = FrameDecoder::new(MTU);
    let (a, b) = (packet(20), packet(30));
    let mut bytes = encode_frame(&a);
    bytes.extend(encode_frame(&b));
    assert_eq!(decoder.push(&bytes), [a.clone(), b.clone()]);
    // A single flag may end one frame and start the next.
    let shared = [&encode_frame(&a)[..], &encode_frame(&b)[1..]].concat();
    assert_eq!(decoder.push(&shared), [a, b]);
}

#[test]
fn noise_before_the_first_flag_and_empty_frames_are_ignored() {
    let mut decoder = FrameDecoder::new(MTU);
    let p = packet(40);
    let bytes = [&[1, 2, 3, 0x7E, 0x7E, 0x7E][..], &encode_frame(&p)].concat();
    assert_eq!(decoder.push(&bytes), [p]);
    assert_eq!(decoder.dropped(), 0);
}

#[test]
fn an_oversized_frame_is_dropped_up_to_the_next_flag() {
    let mut decoder = FrameDecoder::new(MTU);
    let big = encode_frame(&packet(MTU + 1));
    let p = packet(30);
    let bytes = [&big[..], &encode_frame(&p)].concat();
    assert_eq!(decoder.push(&bytes), [p]);
    assert_eq!(decoder.dropped(), 1);
    assert!(decoder.buffered() <= MTU);
}

#[test]
fn res_1_the_decoder_never_holds_more_than_one_packet() {
    let mut decoder = FrameDecoder::new(MTU);
    decoder.push(&[0x7E]);
    for _ in 0..10 {
        decoder.push(&[0x41; 4096]);
        assert!(decoder.buffered() <= MTU);
    }
    assert_eq!(decoder.push(&[0x7E]), Vec::<Vec<u8>>::new());
    assert_eq!(decoder.dropped(), 1);
    // A frame may be longer than the MTU by its access code (spec §6, D132).
    assert_eq!(
        FrameDecoder::new(usize::MAX).max_len(),
        MTU + ACCESS_CODE_MAX
    );
    assert_eq!(FrameDecoder::new(0).max_len(), HEADER_1_LEN);
    let mut partial = FrameDecoder::new(MTU);
    assert_eq!(partial.buffered(), 0);
    partial.push(&[0x7E, 1, 2, 3]);
    assert_eq!(partial.buffered(), 3);
    partial.push(&[0x7D, 0x5E]);
    assert_eq!(partial.buffered(), 4);
}

#[test]
fn a_bad_escape_drops_the_frame() {
    let mut decoder = FrameDecoder::new(MTU);
    let mut body = packet(30);
    body[5] = 0x7D;
    body[6] = 0x41;
    let mut bytes = vec![0x7E];
    bytes.extend(&body);
    bytes.push(0x7E);
    assert!(decoder.push(&bytes).is_empty());
    let dangling = [&[0x7E][..], &packet(25), &[0x7D, 0x7E]].concat();
    assert!(decoder.push(&dangling).is_empty());
    assert_eq!(decoder.dropped(), 2);
    let p = packet(30);
    assert_eq!(decoder.push(&encode_frame(&p)), [p]);
}

#[test]
fn a_frame_shorter_than_a_header_is_dropped() {
    let mut decoder = FrameDecoder::new(MTU);
    assert!(
        decoder
            .push(&encode_frame(&packet(HEADER_1_LEN - 1)))
            .is_empty()
    );
    assert_eq!(decoder.dropped(), 1);
    let p = packet(HEADER_1_LEN);
    assert_eq!(decoder.push(&encode_frame(&p)), [p]);
}
