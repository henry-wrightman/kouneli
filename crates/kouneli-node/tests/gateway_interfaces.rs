//! The browser gateway's interfaces (spec §7, ADR 0014, D117): a driver
//! marks each one as it opens, so it shares the gateway's budgets, and
//! closing it forgets the mark. The budgets themselves are `kouneli-route`'s.
//! Radios are marked the same way, to keep browsers' announces off them
//! (D135).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "the helpers are shared; this test opens by hand")]
mod common;

use common::{LINK, NOW, engine};
use kouneli_types::InterfaceId;

#[test]
fn only_an_open_interface_joins_the_gateway_and_closing_forgets_it() {
    let (mut engine, _) = engine(1);
    let browser = InterfaceId::new(9);
    assert!(!engine.mark_gateway(browser, NOW), "not open yet");
    assert!(!engine.is_gateway(browser));
    assert!(engine.open_interface(browser, 10_000_000, false, NOW));
    assert!(engine.mark_gateway(browser, NOW));
    assert!(engine.is_gateway(browser));
    assert!(!engine.is_gateway(LINK), "a peer isn't");
    engine.close_interface(browser);
    assert!(!engine.is_gateway(browser));
    assert!(engine.open_interface(browser, 10_000_000, false, NOW));
    assert!(!engine.is_gateway(browser), "reopened, it starts unmarked");
    assert!(engine.mark_gateway(browser, NOW));
    assert!(engine.is_gateway(browser));
}

#[test]
fn only_an_open_interface_is_marked_as_a_radio_and_closing_forgets_it() {
    let (mut engine, _) = engine(1);
    let radio = InterfaceId::new(9);
    assert!(!engine.mark_radio(radio), "not open yet");
    assert!(!engine.is_radio(radio));
    assert!(engine.open_interface(radio, 10_000_000, false, NOW));
    assert!(!engine.is_radio(radio), "open, it starts unmarked");
    assert!(engine.mark_radio(radio));
    assert!(engine.is_radio(radio));
    assert!(!engine.is_radio(LINK), "a peer isn't");
    engine.close_interface(radio);
    assert!(!engine.is_radio(radio));
}
