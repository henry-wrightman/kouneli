//! The frames the pinned reference sends and takes, captured between it and
//! `kounelid` (ADR 0004 "Observed by the interop rig", decision register D49).
//! These pin the sizes the ADR records, so a reference that changes them,
//! or a rig that stops seeing them, fails here. Ignored by default, like the
//! other interop tests:
//!
//! ```text
//! KOUNELI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p kounelid --test interop_frames -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use rig::{Amid, Dir, NEEDS, Reference, Running, field, interop, lines, wait_for};

/// The reference's frames' header: flags, hops, destination and context.
const HEADER: usize = 19;

/// `interop/frame_proxy.py` between the reference and `kounelid`, writing every
/// frame to a file.
struct Proxy {
    _process: Running,
    port: u16,
}

impl Proxy {
    fn start(target: u16, capture: &Path) -> Self {
        let python = std::env::var_os("KOUNELI_INTEROP_PYTHON").expect(NEEDS);
        let mut process = Running(
            Command::new(python)
                .arg(interop("frame_proxy.py"))
                .args(["0", &target.to_string()])
                .arg(capture)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let said = lines(process.0.stdout.take().unwrap());
        let listening = wait_for(&said, |line| line.contains("listening")).unwrap();
        let port = listening
            .rsplit_once(' ')
            .unwrap()
            .1
            .trim_end_matches('}')
            .parse()
            .unwrap();
        Self {
            _process: process,
            port,
        }
    }
}

fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// Every frame captured, as (from the reference, bytes).
fn frames(capture: &Path) -> Vec<(bool, Vec<u8>)> {
    fs::read_to_string(capture)
        .unwrap()
        .lines()
        .map(|line| (field(line, "dir") == "a2b", unhex(&field(line, "hex"))))
        .collect()
}

/// The lengths of the frames from one side whose flags byte is `flags`.
fn lengths(frames: &[(bool, Vec<u8>)], from_reference: bool, flags: u8) -> Vec<usize> {
    frames
        .iter()
        .filter(|(from, bytes)| *from == from_reference && bytes[0] == flags)
        .map(|(_, bytes)| bytes.len())
        .collect()
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_frames_have_the_sizes_adr_0004_records() {
    let kounelid = Amid::start();
    let capture_dir = Dir::new("capture");
    let capture = capture_dir.0.join("frames.jsonl");
    let proxy = Proxy::start(kounelid.port, &capture);
    let mut reference = Reference::start(proxy.port);
    reference.hears(&kounelid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(reference.wait("announced").is_some());
    // A single packet, which the reference proves, and Kouneli's link request,
    // which it answers; then a link request of the reference's own.
    assert!(kounelid.send_when_known(&reference.destination, "sizes"));
    assert!(reference.wait("packet").is_some());
    let link = format!(
        r#"{{"cmd": "link", "to": "{}", "app": "ithrane", "aspects": ["zone"]}}"#,
        kounelid.destination
    );
    reference.command(&link);
    assert!(reference.wait("link_requested").is_some());
    std::thread::sleep(Duration::from_secs(1));
    let seen = frames(&capture);
    // Announces both ways: public key, name hash, random part, signature.
    assert_eq!(lengths(&seen, true, 0x01), [HEADER + 148]);
    assert_eq!(lengths(&seen, false, 0x01), [HEADER + 148]);
    // Kouneli's single packet: 6 bytes of plaintext in one AES block.
    assert_eq!(lengths(&seen, false, 0x00), [HEADER + 96]);
    // The reference's implicit delivery proof: the signature alone.
    assert_eq!(lengths(&seen, true, 0x03), [HEADER + 64]);
    // Link requests: Kouneli's two keys, the reference's with 3 signalling bytes.
    assert_eq!(lengths(&seen, false, 0x02), [HEADER + 64]);
    assert_eq!(lengths(&seen, true, 0x02), [HEADER + 67]);
    // The reference's link proof: signature, key, 3 signalling bytes.
    assert_eq!(lengths(&seen, true, 0x0f), [HEADER + 99]);
    // On connecting, a plain packet to `rnstransport.tunnel.synthesize`.
    let tunnel = seen
        .iter()
        .find(|(from, bytes)| *from && bytes[0] == 0x08 && hex_start(bytes) == "91bf0910")
        .expect("no tunnel packet");
    assert_eq!(tunnel.1.len(), HEADER + 176);
}

/// The first 4 bytes of a frame's destination, in hex.
fn hex_start(frame: &[u8]) -> String {
    rig::hex(&frame[2..6])
}

/// The frames from one side on a link with context `context`.
fn on_link(frames: &[(bool, Vec<u8>)], from_reference: bool, flags: u8, context: u8) -> usize {
    frames
        .iter()
        .filter(|(from, bytes)| {
            *from == from_reference && bytes[0] == flags && bytes[18] == context
        })
        .count()
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_each_side_takes_the_others_link_acknowledgements() {
    // A message each way, each acknowledged with a 96-byte proof on the
    // link: the packet's hash and a signature (D24). The reference reports
    // when it took Kouneli's acknowledgement. Kouneli waits at least half a second
    // before resending (D24), so one copy of its message after two seconds
    // means it took the reference's.
    let kounelid = Amid::start();
    let capture_dir = Dir::new("capture-acks");
    let capture = capture_dir.0.join("frames.jsonl");
    let proxy = Proxy::start(kounelid.port, &capture);
    let mut reference = Reference::start(proxy.port);
    links_both_ways(&kounelid, &mut reference);
    reference.channel_send(1, &[0, 4, b'x']);
    assert!(
        reference.wait("channel_delivered").is_some(),
        "the reference didn't take Kouneli's acknowledgement"
    );
    std::thread::sleep(Duration::from_secs(2));
    let seen = frames(&capture);
    const LINK_DATA: u8 = 0x0c;
    const LINK_PROOF: u8 = 0x0f;
    const CHANNEL: u8 = 0x0e;
    assert_eq!(
        on_link(&seen, false, LINK_DATA, CHANNEL),
        1,
        "Kouneli resent"
    );
    assert_eq!(
        on_link(&seen, true, LINK_DATA, CHANNEL),
        1,
        "the reference resent"
    );
    for from_reference in [true, false] {
        let acks = proof_lengths(&seen, from_reference, LINK_PROOF);
        assert_eq!(acks, [HEADER + 96], "from the reference: {from_reference}");
    }
}

/// Kouneli opens a link to the reference and sends on it, then the reference
/// opens one back.
fn links_both_ways(kounelid: &Amid, reference: &mut Reference) {
    reference.hears(kounelid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "opens a link"));
    assert!(reference.wait("link_established").is_some());
    assert!(
        kounelid
            .send(&reference.destination, "on it")
            .status
            .success()
    );
    assert!(reference.wait("channel_message").is_some());
    reference.link_to(kounelid);
    assert!(reference.wait("link_established").is_some());
}

/// The lengths of the link proofs one side sent, with context 0.
fn proof_lengths(seen: &[(bool, Vec<u8>)], from_reference: bool, proof: u8) -> Vec<usize> {
    seen.iter()
        .filter(|(from, bytes)| *from == from_reference && bytes[0] == proof && bytes[18] == 0)
        .map(|(_, bytes)| bytes.len())
        .collect()
}
