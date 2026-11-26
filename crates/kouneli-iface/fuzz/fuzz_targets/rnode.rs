//! An arbitrary serial stream from an RNode, split into reads anywhere, fed to
//! a KISS decoder and the RNode parser (invariants WIRE-1, RES-1, decision
//! register D55): never panics, never holds more than one frame, returns the
//! same frames read in pieces as in one go, and every setting or packet that
//! parses encodes back to the same bytes, which decode to the same frame.

#![no_main]

use kouneli_iface::rnode::{DeviceFrame, encode_command, encode_packet, parse};
use kouneli_iface::{FrameDecoder, Framing};
use kouneli_types::limits::MTU;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&split, stream)) = data.split_first() else {
        return;
    };
    let max_len = MTU.saturating_add(1);
    let step = usize::from(split).max(1);
    let mut whole = FrameDecoder::with_framing(Framing::Kiss, max_len);
    let expected = whole.push(stream);
    let mut pieces = FrameDecoder::with_framing(Framing::Kiss, max_len);
    let mut got = Vec::new();
    for read in stream.chunks(step) {
        got.extend(pieces.push(read));
        assert!(pieces.buffered() <= max_len);
    }
    assert_eq!(got, expected);
    assert_eq!(pieces.dropped(), whole.dropped());
    for frame in &got {
        assert!((1..=max_len).contains(&frame.len()));
        let encoded = match parse(frame) {
            Ok(DeviceFrame::Setting(command)) => encode_command(command),
            Ok(DeviceFrame::Packet(packet)) => encode_packet(packet).unwrap(),
            Ok(DeviceFrame::Detected | DeviceFrame::Other { .. }) | Err(_) => continue,
        };
        assert_eq!(encoded, Framing::Kiss.encode(frame));
        // And the escaping reads back: the frame survives a fresh decoder.
        let mut fresh = FrameDecoder::with_framing(Framing::Kiss, max_len);
        assert_eq!(fresh.push(&encoded), [frame.clone()]);
    }
});
