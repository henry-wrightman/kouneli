//! Fixture.

pub fn read(x: &u8) -> u8 {
    let p: *const u8 = x;
    unsafe { *p }
}
