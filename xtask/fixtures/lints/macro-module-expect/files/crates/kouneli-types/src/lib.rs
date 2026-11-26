//! Fixture.

macro_rules! wrap {
    ($($t:tt)*) => {
        pub mod inner {
            #![expect(clippy::unwrap_used, reason = "fixture: hidden in a macro")]
            $($t)*
        }
    };
}

wrap! {
    pub fn first(x: Option<u8>) -> u8 {
        x.unwrap()
    }
}
