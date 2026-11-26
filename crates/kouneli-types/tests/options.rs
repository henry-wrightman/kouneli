//! Send options (spec §12, ADR 0012): a hold, zero unless asked for, and at
//! most seven days.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::time::Duration;

use kouneli_types::SendOptions;
use kouneli_types::limits::HOLD_MAX;

#[test]
fn no_options_mean_no_hold() {
    assert_eq!(SendOptions::new().held_for(), Duration::ZERO);
    assert_eq!(SendOptions::default().held_for(), Duration::ZERO);
}

#[test]
fn a_hold_is_kept_up_to_seven_days_and_cut_there() {
    let hour = Duration::from_secs(3_600);
    assert_eq!(SendOptions::new().hold(hour).held_for(), hour);
    assert_eq!(HOLD_MAX, Duration::from_secs(7 * 24 * 3_600));
    assert_eq!(SendOptions::new().hold(HOLD_MAX).held_for(), HOLD_MAX);
    let eight_days = HOLD_MAX.saturating_add(Duration::from_secs(86_400));
    assert_eq!(SendOptions::new().hold(eight_days).held_for(), HOLD_MAX);
}
