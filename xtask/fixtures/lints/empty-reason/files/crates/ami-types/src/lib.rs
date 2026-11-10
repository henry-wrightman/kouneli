//! Fixture.

#[expect(clippy::unwrap_used, reason = "")]
pub fn first(x: Option<u8>) -> u8 {
    x.unwrap()
}
