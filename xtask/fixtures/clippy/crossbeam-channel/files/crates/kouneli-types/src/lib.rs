//! Fixture.

pub fn open() {
    let _c = crossbeam_channel::unbounded::<u8>();
}
