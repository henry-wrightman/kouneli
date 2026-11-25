//! Interop with reference destinations that use stamps (spec §8, invariant
//! COMPAT-1, ADR 0004). The reference's instance settings `enable_stamping`
//! and `enforce_stamps` are off by default. With defaults, a link-request
//! cost is neither announced nor enforced. With stamping on, announces carry
//! a stamp where app data goes, signed with it, and Kouneli still takes them.
//! With enforcement on, the reference ignores Kouneli's announces, which carry
//! no stamp. A reference that changes any of this fails here, which is the
//! point: Kouneli must then make and check stamps.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default:
//!
//! ```text
//! KOUNELI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p kounelid --test interop_costs -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::time::Duration;

use rig::{Amid, Reference, field, hex, wait_within};

/// The reference with `flags`, asking a link cost of 8 and announcing it,
/// and an `kounelid` it is connected to.
fn costly(flags: &[&str]) -> (Amid, Reference) {
    let kounelid = Amid::start();
    let mut reference = Reference::start_flagged(kounelid.port, flags);
    reference.command(r#"{"cmd": "set_link_cost", "cost": 8}"#);
    let cost = reference.wait("link_cost").expect("no cost set");
    assert!(cost.contains("\"cost\": 8.0"), "{cost}");
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(reference.wait("announced").is_some());
    (kounelid, reference)
}

/// Sends `text` from `kounelid` to the reference until `kounelid` has its path. A
/// stamp takes work, so a stamped announce may come late: this waits up to
/// a minute. The driver keeps its stamps cheap; at the reference's default
/// value a stamp takes about a minute on average, and often longer.
fn send_until_known(kounelid: &Amid, reference: &Reference, text: &str) {
    let until = std::time::Instant::now()
        .checked_add(Duration::from_secs(60))
        .unwrap();
    while !kounelid.send(&reference.destination, text).status.success() {
        assert!(
            std::time::Instant::now() < until,
            "no path from the announce"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Sends one message from `kounelid` to the reference, which also asks for a
/// link, and returns whether the packet arrived and whether a link opened,
/// waiting for both together so their order doesn't matter.
fn send_and_watch(kounelid: &Amid, reference: &Reference) -> (bool, bool) {
    send_until_known(kounelid, reference, "despite the cost");
    let mut expected = vec![4];
    expected.extend_from_slice(b"despite the cost");
    let (mut arrived, mut linked) = (false, false);
    wait_within(&reference.events, Duration::from_secs(10), |line| {
        if line.contains("\"event\": \"packet\"") {
            assert_eq!(field(line, "data"), hex(&expected));
            arrived = true;
        }
        linked |= line.contains("\"event\": \"link_established\"");
        arrived && linked
    });
    (arrived, linked)
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_with_default_settings_a_link_cost_is_neither_announced_nor_enforced() {
    let (kounelid, reference) = costly(&[]);
    reference.hears(&kounelid);
    assert_eq!(send_and_watch(&kounelid, &reference), (true, true));
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_kouneli_takes_a_stamped_announce() {
    let (kounelid, reference) = costly(&["--stamping"]);
    reference.hears(&kounelid);
    let (arrived, _) = send_and_watch(&kounelid, &reference);
    assert!(arrived, "Kouneli had no path from the stamped announce");
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_with_stamps_enforced_the_reference_ignores_amis_announces() {
    let (kounelid, reference) = costly(&["--stamping", "--enforce-stamps"]);
    let heard = wait_within(&reference.events, Duration::from_secs(10), |line| {
        line.contains("\"event\": \"announce\"")
            && field(line, "destination") == kounelid.destination
    });
    assert!(
        heard.is_none(),
        "the reference took an announce with no stamp"
    );
    // Kouneli still learns the reference's path from its stamped announce.
    send_until_known(&kounelid, &reference, "despite the cost");
}
