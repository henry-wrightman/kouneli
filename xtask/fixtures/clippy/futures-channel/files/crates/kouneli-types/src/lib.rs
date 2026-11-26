//! Fixture.

pub fn open() {
    let _c = futures_channel::mpsc::unbounded::<u8>();
}
