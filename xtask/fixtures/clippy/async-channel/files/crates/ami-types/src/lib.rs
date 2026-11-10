//! Fixture.

pub fn open() {
    let _c = async_channel::unbounded::<u8>();
}
