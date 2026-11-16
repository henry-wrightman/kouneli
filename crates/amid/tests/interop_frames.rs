//! The frames the pinned reference sends and takes, captured between it and
//! `amid` (ADR 0004 "Observed by the interop rig", decision register D49).
//! These pin the sizes the ADR records, so a reference that changes them,
//! or a rig that stops seeing them, fails here. Ignored by default, like the
//! other interop tests:
//!
//! ```text
//! AMI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p amid --test interop_frames -- --ignored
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

/// `interop/frame_proxy.py` between the reference and `amid`, writing every
/// frame to a file.
struct Proxy {
    _process: Running,
    port: u16,
}

impl Proxy {
    fn start(target: u16, capture: &Path) -> Self {
        let python = std::env::var_os("AMI_INTEROP_PYTHON").expect(NEEDS);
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
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_frames_have_the_sizes_adr_0004_records() {
    let amid = Amid::start();
    let capture_dir = Dir::new("capture");
    let capture = capture_dir.0.join("frames.jsonl");
    let proxy = Proxy::start(amid.port, &capture);
    let mut reference = Reference::start(proxy.port);
    reference.hears(&amid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(reference.wait("announced").is_some());
    // A single packet, which the reference proves, and Ami's link request,
    // which it answers; then a link request of the reference's own.
    assert!(amid.send_when_known(&reference.destination, "sizes"));
    assert!(reference.wait("packet").is_some());
    let link = format!(
        r#"{{"cmd": "link", "to": "{}", "app": "kizuna", "aspects": ["zone"]}}"#,
        amid.destination
    );
    reference.command(&link);
    assert!(reference.wait("link_requested").is_some());
    std::thread::sleep(Duration::from_secs(1));
    let seen = frames(&capture);
    // Announces both ways: public key, name hash, random part, signature.
    assert_eq!(lengths(&seen, true, 0x01), [HEADER + 148]);
    assert_eq!(lengths(&seen, false, 0x01), [HEADER + 148]);
    // Ami's single packet: 6 bytes of plaintext in one AES block.
    assert_eq!(lengths(&seen, false, 0x00), [HEADER + 96]);
    // The reference's implicit delivery proof: the signature alone.
    assert_eq!(lengths(&seen, true, 0x03), [HEADER + 64]);
    // Link requests: Ami's two keys, the reference's with 3 signalling bytes.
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
