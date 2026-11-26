//! Fixture.

pub fn open() {
    let _c = tokio::sync::mpsc::unbounded_channel::<u8>();
}
