//! Interop with reference destinations that use stamps (spec §8, invariant
//! COMPAT-1, ADR 0004). The reference's instance settings `enable_stamping`
//! and `enforce_stamps` are off by default. With defaults, a link-request
//! cost is neither announced nor enforced. With stamping on, announces carry
//! a stamp where app data goes, signed with it, and Ami still takes them.
//! With enforcement on, the reference ignores Ami's announces, which carry
//! no stamp. A reference that changes any of this fails here, which is the
//! point: Ami must then make and check stamps.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default:
//!
//! ```text
//! AMI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p amid --test interop_costs -- --ignored
//! ```

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::time::Duration;

use rig::{Amid, Reference, field, hex, wait_within};

/// The reference with `flags`, asking a link cost of 8 and announcing it,
/// and an `amid` it is connected to.
fn costly(flags: &[&str]) -> (Amid, Reference) {
    let amid = Amid::start();
    let mut reference = Reference::start_flagged(amid.port, flags);
    reference.command(r#"{"cmd": "set_link_cost", "cost": 8}"#);
    let cost = reference.wait("link_cost").expect("no cost set");
    assert!(cost.contains("\"cost\": 8.0"), "{cost}");
    reference.command(r#"{"cmd": "announce"}"#);
    assert!(reference.wait("announced").is_some());
    (amid, reference)
}

/// Sends `text` from `amid` to the reference until `amid` has its path. A
/// stamp takes work, so a stamped announce may come late: this waits up to
/// a minute. The driver keeps its stamps cheap; at the reference's default
/// value a stamp takes about a minute on average, and often longer.
fn send_until_known(amid: &Amid, reference: &Reference, text: &str) {
    let until = std::time::Instant::now()
        .checked_add(Duration::from_secs(60))
        .unwrap();
    while !amid.send(&reference.destination, text).status.success() {
        assert!(
            std::time::Instant::now() < until,
            "no path from the announce"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Sends one message from `amid` to the reference, which also asks for a
/// link, and returns whether the packet arrived and whether a link opened,
/// waiting for both together so their order doesn't matter.
fn send_and_watch(amid: &Amid, reference: &Reference) -> (bool, bool) {
    send_until_known(amid, reference, "despite the cost");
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
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_with_default_settings_a_link_cost_is_neither_announced_nor_enforced() {
    let (amid, reference) = costly(&[]);
    reference.hears(&amid);
    assert_eq!(send_and_watch(&amid, &reference), (true, true));
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_ami_takes_a_stamped_announce() {
    let (amid, reference) = costly(&["--stamping"]);
    reference.hears(&amid);
    let (arrived, _) = send_and_watch(&amid, &reference);
    assert!(arrived, "Ami had no path from the stamped announce");
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_with_stamps_enforced_the_reference_ignores_amis_announces() {
    let (amid, reference) = costly(&["--stamping", "--enforce-stamps"]);
    let heard = wait_within(&reference.events, Duration::from_secs(10), |line| {
        line.contains("\"event\": \"announce\"") && field(line, "destination") == amid.destination
    });
    assert!(
        heard.is_none(),
        "the reference took an announce with no stamp"
    );
    // Ami still learns the reference's path from its stamped announce.
    send_until_known(&amid, &reference, "despite the cost");
}
