//! Interop with the pinned reference Reticulum (spec §4, §15, invariant
//! COMPAT-1, ADR 0004, decision register D49). Each test runs `amid` and the
//! reference as separate programs on 127.0.0.1: the reference through Ami's
//! own driver, `interop/reference_peer.py`, as a TCP client of `amid`.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default. Run them with the venv's Python in
//! `AMI_INTEROP_PYTHON`:
//!
//! ```text
//! AMI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p amid --test interop -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod rig;

use std::time::Duration;

use rig::{Amid, Reference, field, hex, wait_for};

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_takes_amis_announce() {
    let amid = Amid::start();
    let reference = Reference::start(amid.port);
    reference.hears(&amid);
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_ami_takes_the_references_announce_and_its_single_packet_opens_there() {
    let amid = Amid::start();
    let mut reference = Reference::start(amid.port);
    reference.hears(&amid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(reference.wait("announced").is_some());
    // Long enough for the announce to cross 127.0.0.1. The first send must
    // succeed: a refused one would ask for the path, and the answer, not
    // the announce, would make a later one succeed.
    std::thread::sleep(Duration::from_secs(1));
    let sent = amid.send(&reference.destination, "hello reference");
    assert!(sent.status.success(), "{sent:?}");
    let got = reference
        .wait("packet")
        .expect("no packet at the reference");
    // Ami's class byte (D29), then the text.
    let mut expected = vec![4];
    expected.extend_from_slice(b"hello reference");
    assert_eq!(field(&got, "data"), hex(&expected));
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_single_packet_from_the_reference_reaches_an_ami_stream() {
    let amid = Amid::start();
    let (_subscriber, messages) = amid.subscribe();
    let mut reference = Reference::start(amid.port);
    reference.hears(&amid);
    let mut payload = vec![2];
    payload.extend_from_slice(b"hello ami");
    reference.send_to(&amid, &payload);
    let got = wait_for(&messages, |_| true).expect("nothing reached the stream");
    assert_eq!(got, r#"Payment text "hello ami""#);
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_answers_amis_path_request() {
    // The reference hasn't announced, so Ami's first send finds no path and
    // asks for one (D44); the reference answers for its own destination.
    let amid = Amid::start();
    let reference = Reference::start(amid.port);
    reference.hears(&amid);
    let refused = amid.send(&reference.destination, "early");
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("NoPath"),
        "{refused:?}"
    );
    assert!(amid.send_when_known(&reference.destination, "after the answer"));
    assert!(reference.wait("packet").is_some());
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_link_from_ami_opens_at_the_reference() {
    // Ami's first send to a neighbour starts a link (D31). The reference
    // opens its side once Ami's RTT packet arrives, after Ami checked the
    // reference's proof with its signalling bytes (D50).
    let amid = Amid::start();
    let mut reference = Reference::start(amid.port);
    reference.hears(&amid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(amid.send_when_known(&reference.destination, "open a link"));
    let opened = reference
        .wait("link_established")
        .expect("no link at the reference");
    assert_eq!(field(&opened, "side"), "responder");
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_link_from_the_reference_opens_with_ami() {
    // The reference's request carries signalling bytes, and its link opens
    // once Ami's proof, with Ami's own signalling, verifies (D50).
    let amid = Amid::start();
    let mut reference = Reference::start(amid.port);
    reference.hears(&amid);
    let link = format!(
        r#"{{"cmd": "link", "to": "{}", "app": "kizuna", "aspects": ["zone"]}}"#,
        amid.destination
    );
    reference.command(&link);
    let requested = reference.wait("link_requested").unwrap();
    let opened = reference
        .wait("link_established")
        .expect("no link from Ami's proof");
    assert_eq!(field(&opened, "side"), "initiator");
    assert_eq!(field(&opened, "link"), field(&requested, "link"));
}
