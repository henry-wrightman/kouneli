//! Interop with the pinned reference Reticulum as a transport node, and
//! about how announces are ordered (spec §8, invariant COMPAT-1, ADR 0004).
//! The reference takes a new announce for a destination only when the
//! emission time in its random part is later than any it has seen, so Kouneli's
//! must carry the time too.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default:
//!
//! ```text
//! KOUNELI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p kounelid --test interop_transport -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::time::Duration;

use rig::{Amid, Reference, free_port, wait_for};

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_takes_each_fresh_announce_from_a_restarted_kounelid() {
    let mut kounelid = Amid::start();
    let reference = Reference::start(kounelid.port);
    reference.hears(&kounelid);
    // Each restart signs a fresh announce. With a random emission time,
    // five in a row are taken only one time in 120.
    for _ in 0..4 {
        // Emission times count seconds, so keep restarts a second apart.
        std::thread::sleep(Duration::from_millis(1100));
        kounelid = kounelid.restart();
        // The reference's TCP client reconnects on its own and keeps one
        // interface, so only the announce's contents decide.
        reference.hears(&kounelid);
    }
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_reference_transport_node_relays_between_two_amids() {
    let port = free_port();
    let reference = Reference::start_transport_server(port);
    let a = Amid::connecting(port);
    let (_subscriber, messages) = a.subscribe();
    let b = Amid::connecting(port);
    reference.hears(&b);
    assert!(b.send_when_known(&a.destination, "through the relay"));
    let got = wait_for(&messages, |_| true).expect("nothing reached A's stream");
    assert!(got.contains("through the relay"), "{got}");
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_reference_transport_node_answers_amis_path_request_for_another() {
    let port = free_port();
    let reference = Reference::start_transport_server(port);
    let a = Amid::connecting(port);
    let (_subscriber, messages) = a.subscribe();
    reference.hears(&a);
    // Past the reference's relay of A's announce and its one retry, so B
    // can learn the path only by asking.
    std::thread::sleep(Duration::from_secs(10));
    let b = Amid::connecting(port);
    reference.hears(&b);
    let first = b.send(&a.destination, "asked for");
    assert!(!first.status.success(), "B knew A's path without asking");
    assert!(b.send_when_known(&a.destination, "asked for"));
    let got = wait_for(&messages, |_| true).expect("nothing reached A's stream");
    assert!(got.contains("asked for"), "{got}");
}
