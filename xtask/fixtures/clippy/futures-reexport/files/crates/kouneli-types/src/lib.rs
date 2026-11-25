//! Fixture.

pub fn open() {
    let _c = futures::channel::mpsc::unbounded::<u8>();
}
