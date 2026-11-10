//! Fixture.

pub fn first(x: Option<u8>) -> u8 {
    x.expect("present")
}
