//! Interop with the pinned reference Reticulum over UDP (spec §7, invariant
//! COMPAT-1, decision register D28, D49): `kounelid` and the reference each with
//! one UDP interface on 127.0.0.1, sending to the other's port. A datagram
//! carries one packet, with no framing.
//!
//! UDP has no connection, so neither side announces when the other appears:
//! a test asks for the path it needs, as a node joining a quiet network
//! would. Ignored by default, like the other interop tests:
//!
//! ```text
//! KOUNELI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p kounelid --test interop_udp -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::time::{Duration, Instant};

use rig::{Amid, Reference, UDP_PORTS, field, free_udp_ports, hex, wait_for};

/// `kounelid`, with `extra` flags, and the reference, each on its own UDP
/// port.
fn pair_with(extra: &[&str]) -> (Amid, Reference) {
    let _ports = UDP_PORTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (kouneli_port, reference_port) = free_udp_ports();
    let kounelid = Amid::start_udp(kouneli_port, reference_port, extra);
    let reference = Reference::start_udp(reference_port, kouneli_port);
    (kounelid, reference)
}

fn pair() -> (Amid, Reference) {
    pair_with(&[])
}

/// Asks the reference to find `kounelid`'s destination, every few seconds,
/// and waits until it has.
fn reference_finds(reference: &mut Reference, kounelid: &Amid) {
    let until = Instant::now().checked_add(Duration::from_secs(15)).unwrap();
    let ask = format!(
        r#"{{"cmd": "request_path", "to": "{}"}}"#,
        kounelid.destination
    );
    let check = format!(r#"{{"cmd": "has_path", "to": "{}"}}"#, kounelid.destination);
    let mut asked = Instant::now();
    reference.command(&ask);
    while Instant::now() < until {
        reference.command(&check);
        let known = reference.wait("has_path").unwrap();
        if known.contains("\"value\": true") {
            return;
        }
        if asked.elapsed() > Duration::from_secs(3) {
            reference.command(&ask);
            asked = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("the reference never found Kouneli's destination");
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_over_udp_a_single_packet_from_kouneli_opens_at_the_reference() {
    let (kounelid, mut reference) = pair();
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "over udp"));
    let got = reference
        .wait("packet")
        .expect("no packet at the reference");
    assert_eq!(field(&got, "data"), hex(b"\x04over udp"));
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_over_udp_the_reference_finds_kouneli_and_reaches_its_stream() {
    // The reference asks for Kouneli's path, and Kouneli answers it (D44).
    let (kounelid, mut reference) = pair();
    let (_subscriber, messages) = kounelid.subscribe();
    reference_finds(&mut reference, &kounelid);
    reference.send_to(&kounelid, b"\x02over udp");
    let got = wait_for(&messages, |_| true).expect("nothing reached the stream");
    assert_eq!(got, r#"Payment text "over udp""#);
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_over_udp_links_open_and_carry_messages_both_ways() {
    let (kounelid, mut reference) = pair();
    let (_subscriber, messages) = kounelid.subscribe();
    // Kouneli's link: its first send starts it, its second goes on it.
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "opens"));
    assert!(reference.wait("link_established").is_some());
    assert!(
        kounelid
            .send(&reference.destination, "on it")
            .status
            .success()
    );
    let got = reference
        .wait("channel_message")
        .expect("nothing on Kouneli's link");
    assert_eq!(field(&got, "data"), hex(b"\x00\x04on it"));
    // The reference's link, and a message Kouneli acknowledges.
    reference_finds(&mut reference, &kounelid);
    reference.link_to(&kounelid);
    assert!(reference.wait("link_established").is_some());
    reference.channel_send(1, b"\x00\x01vote");
    let got = wait_for(&messages, |_| true).expect("nothing on the reference's link");
    assert_eq!(got, r#"Consensus text "vote""#);
    assert!(reference.wait("channel_delivered").is_some());
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_over_udp_delivery_proofs_cross_both_ways() {
    let (kounelid, mut reference) = pair_with(&["--prove-deliveries"]);
    let (_subscriber, messages) = kounelid.subscribe();
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(kounelid.send_when_known(&reference.destination, "prove it"));
    let until = Instant::now().checked_add(Duration::from_secs(15)).unwrap();
    while !kounelid
        .status()
        .lines()
        .any(|line| line == "deliveries_proven 1")
    {
        assert!(Instant::now() < until, "{}", kounelid.status());
        std::thread::sleep(Duration::from_millis(100));
    }
    reference_finds(&mut reference, &kounelid);
    reference.send_to(&kounelid, b"\x04prove me");
    assert!(wait_for(&messages, |_| true).is_some());
    assert!(
        reference.wait("delivered").is_some(),
        "no proof from Kouneli"
    );
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_over_udp_the_reference_answers_amis_path_request() {
    // The reference hasn't announced, so Kouneli's first send finds no path and
    // asks for one (D44); the reference answers for its own destination.
    let (kounelid, reference) = pair();
    let refused = kounelid.send(&reference.destination, "early");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("NoPath"),
        "{refused:?}"
    );
    assert!(kounelid.send_when_known(&reference.destination, "after the answer"));
    assert!(reference.wait("packet").is_some());
}
