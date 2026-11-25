//! Kouneli to Kouneli over Bluetooth LE, phone to phone (D71, ADR 0007, ADR 0010):
//! the rig app on two phones, each a node with only Bluetooth, finds the
//! other, links, and carries messages both ways. No reference: the gate
//! tests Bluetooth between Kouneli nodes.
//!
//! Needs two phones with USB debugging on, Bluetooth on and the rig app's
//! Bluetooth permissions granted: `KOUNELI_INTEROP_BLE="SERIAL_A SERIAL_B"`.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::time::Duration;

use rig::android::Session;
use rig::wait_within;

const NEEDS: &str = r#"needs two phones: KOUNELI_INTEROP_BLE="SERIAL_A SERIAL_B""#;

/// Long enough for both phones to advertise, scan, connect and announce.
const BLUETOOTH: Duration = Duration::from_secs(120);

fn phones() -> (String, String) {
    let serials = std::env::var("KOUNELI_INTEROP_BLE").expect(NEEDS);
    let mut serials = serials.split_whitespace().map(str::to_owned);
    (serials.next().expect(NEEDS), serials.next().expect(NEEDS))
}

/// Sends `text` from `from` to `to` until it goes, as an app would after
/// `NoPath`, and waits for it on `to`'s stream.
fn crosses(from: &Session, to: &Session, text: &str) -> bool {
    let (_subscriber, messages) = to.subscribe();
    let until = std::time::Instant::now().checked_add(BLUETOOTH).unwrap();
    while std::time::Instant::now() < until {
        if from.send(&to.destination, text).status.success() {
            let wanted = format!("Bulk text {text:?}");
            return wait_within(&messages, BLUETOOTH, |line| line == wanted).is_some();
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    false
}

#[test]
#[ignore = "needs two phones: KOUNELI_INTEROP_BLE=\"SERIAL_A SERIAL_B\""]
fn d71_two_phones_carry_messages_both_ways_over_bluetooth() {
    let (a, b) = phones();
    let (on_a, on_b) = (
        Session::start(&a, "bluetooth"),
        Session::start(&b, "bluetooth"),
    );
    assert!(
        crosses(&on_a, &on_b, "a to b"),
        "nothing crossed from {a} to {b}"
    );
    assert!(
        crosses(&on_b, &on_a, "b to a"),
        "nothing crossed from {b} to {a}"
    );
    assert!(on_a.status().starts_with("links "));
}
