//! Interop with the pinned reference Reticulum (spec §4, §15, invariant
//! COMPAT-1, ADR 0004, decision register D49). Each test runs `kounelid` and the
//! reference as separate programs on 127.0.0.1: the reference through Kouneli's
//! own driver, `interop/reference_peer.py`, as a TCP client of `kounelid`.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default. Run them with the venv's Python in
//! `KOUNELI_INTEROP_PYTHON`:
//!
//! ```text
//! KOUNELI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p kounelid --test interop -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::time::Duration;

use rig::{Amid, Reference, field, hex, wait_for, wait_within};

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_takes_amis_announce() {
    let kounelid = Amid::start();
    let reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_kouneli_takes_the_references_announce_and_its_single_packet_opens_there() {
    let kounelid = Amid::start();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(reference.wait("announced").is_some());
    // Long enough for the announce to cross 127.0.0.1. The first send must
    // succeed: a refused one would ask for the path, and the answer, not
    // the announce, would make a later one succeed.
    std::thread::sleep(Duration::from_secs(1));
    let sent = kounelid.send(&reference.destination, "hello reference");
    assert!(sent.status.success(), "{sent:?}");
    let got = reference
        .wait("packet")
        .expect("no packet at the reference");
    // Kouneli's class byte (D29), then the text.
    let mut expected = vec![4];
    expected.extend_from_slice(b"hello reference");
    assert_eq!(field(&got, "data"), hex(&expected));
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_single_packet_from_the_reference_reaches_an_kouneli_stream() {
    let kounelid = Amid::start();
    let (_subscriber, messages) = kounelid.subscribe();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    let mut payload = vec![2];
    payload.extend_from_slice(b"hello ami");
    reference.send_to(&kounelid, &payload);
    let got = wait_for(&messages, |_| true).expect("nothing reached the stream");
    assert_eq!(got, r#"Payment text "hello ami""#);
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_answers_amis_path_request() {
    // The reference hasn't announced, so Kouneli's first send finds no path and
    // asks for one (D44); the reference answers for its own destination.
    let kounelid = Amid::start();
    let reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    let refused = kounelid.send(&reference.destination, "early");
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("NoPath"),
        "{refused:?}"
    );
    assert!(kounelid.send_when_known(&reference.destination, "after the answer"));
    assert!(reference.wait("packet").is_some());
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_link_from_kouneli_opens_at_the_reference() {
    // Kouneli's first send to a neighbour starts a link (D31). The reference
    // opens its side once Kouneli's RTT packet arrives, after Kouneli checked the
    // reference's proof with its signalling bytes (D50).
    let kounelid = Amid::start();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "open a link"));
    let opened = reference
        .wait("link_established")
        .expect("no link at the reference");
    assert_eq!(field(&opened, "side"), "responder");
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_link_from_the_reference_opens_with_ami() {
    // The reference's request carries signalling bytes, and its link opens
    // once Kouneli's proof, with Kouneli's own signalling, verifies (D50).
    let kounelid = Amid::start();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    let link = format!(
        r#"{{"cmd": "link", "to": "{}", "app": "ithrane", "aspects": ["zone"]}}"#,
        kounelid.destination
    );
    reference.command(&link);
    let requested = reference.wait("link_requested").unwrap();
    let opened = reference
        .wait("link_established")
        .expect("no link from Kouneli's proof");
    assert_eq!(field(&opened, "side"), "initiator");
    assert_eq!(field(&opened, "link"), field(&requested, "link"));
}

/// Kouneli's frame for an application message on a link (D26, D31): the frame
/// byte, the class byte, then the payload.
fn link_message(class: u8, text: &[u8]) -> Vec<u8> {
    let mut message = vec![0, class];
    message.extend_from_slice(text);
    message
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_message_on_amis_link_reaches_the_reference() {
    // The reference's channel takes Kouneli's envelope (D24) as message type 1,
    // the initiator's, and hands over Kouneli's frame unchanged.
    let kounelid = Amid::start();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "opens the link"));
    let opened = reference.wait("link_established").unwrap();
    assert!(
        kounelid
            .send(&reference.destination, "on the link")
            .status
            .success()
    );
    let got = reference
        .wait("channel_message")
        .expect("nothing on the link");
    assert_eq!(field(&got, "link"), field(&opened, "link"));
    assert!(got.contains("\"msgtype\": 1,"), "{got}");
    assert_eq!(field(&got, "data"), hex(&link_message(4, b"on the link")));
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_message_on_the_references_link_reaches_an_kouneli_stream() {
    let kounelid = Amid::start();
    let (_subscriber, messages) = kounelid.subscribe();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    reference.link_to(&kounelid);
    assert!(reference.wait("link_established").is_some());
    reference.channel_send(1, &link_message(1, b"vote"));
    let got = wait_for(&messages, |_| true).expect("nothing reached the stream");
    assert_eq!(got, r#"Consensus text "vote""#);
    assert!(reference.wait("channel_delivered").is_some());
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_link_the_reference_closes_is_closed_at_kouneli_and_sends_go_on() {
    // On a fast link the reference closes a link it hears nothing on within
    // about 15 seconds (ADR 0004). Kouneli takes its close packet, so the next
    // send goes as a single packet and opens a new link.
    let kounelid = Amid::start();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "opens the link"));
    assert!(reference.wait("link_established").is_some());
    assert!(
        kounelid.status().lines().any(|line| line == "links 1"),
        "{}",
        kounelid.status()
    );
    let closed = wait_within(&reference.events, Duration::from_secs(60), |line| {
        line.contains("\"event\": \"link_closed\"")
    });
    assert!(closed.is_some(), "the reference kept the link");
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        kounelid.status().lines().any(|line| line == "links 0"),
        "{}",
        kounelid.status()
    );
    assert!(
        kounelid
            .send(&reference.destination, "after")
            .status
            .success()
    );
    let got = reference.wait("packet").expect("the send after was lost");
    assert_eq!(field(&got, "data"), hex(b"\x04after"));
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_kouneli_counts_the_references_implicit_proof_of_its_packet() {
    // The rig's driver sets the reference to prove every packet it receives
    // (`PROVE_ALL`), which it does implicitly (D52).
    let kounelid = Amid::start();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "prove this"));
    assert!(reference.wait("packet").is_some());
    let until = std::time::Instant::now() + Duration::from_secs(15);
    while !kounelid
        .status()
        .lines()
        .any(|line| line == "deliveries_proven 1")
    {
        assert!(std::time::Instant::now() < until, "{}", kounelid.status());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_takes_amis_implicit_proof() {
    let kounelid = Amid::start_with(&["--prove-deliveries"]);
    let (_subscriber, messages) = kounelid.subscribe();
    let mut reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    reference.send_to(&kounelid, b"\x04prove me");
    assert!(wait_for(&messages, |_| true).is_some());
    assert!(
        reference.wait("delivered").is_some(),
        "the reference didn't take Kouneli's proof"
    );
}
