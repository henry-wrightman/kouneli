//! Fixture.

#[allow(clippy::unwrap_used, reason = "fixture: allow instead of expect")]
pub fn first(x: Option<u8>) -> u8 {
    x.unwrap()
}
