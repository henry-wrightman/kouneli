//! Path request parsing (spec §8, decision register D44). Two shapes per
//! input: the bytes as a whole packet, and the bytes as the payload of a
//! packet to the path request destination, so the length rules run on every
//! input. Neither may panic, and anything read must encode to an equal
//! request.

#![no_main]

use kouneli_types::limits::MTU;
use kouneli_wire::{Packet, PathRequest, path_request_destination};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(packet) = Packet::parse(data, MTU) {
        let _ = PathRequest::parse(&packet);
    }
    let template = PathRequest::new(path_request_destination(), None, [0; 16]).encode();
    let Ok(template) = Packet::parse(&template, MTU) else {
        return;
    };
    let Ok(request) = PathRequest::parse(&Packet {
        payload: data,
        ..template
    }) else {
        return;
    };
    let again = request.encode();
    let reread = Packet::parse(&again, MTU)
        .ok()
        .and_then(|packet| PathRequest::parse(&packet).ok());
    assert_eq!(reread, Some(request));
});
