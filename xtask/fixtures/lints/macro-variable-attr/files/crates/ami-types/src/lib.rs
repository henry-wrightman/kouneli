//! Fixture.

macro_rules! lint {
    ($kind:ident) => {
        #[$kind(clippy::unwrap_used)]
        pub fn first(x: Option<u8>) -> u8 {
            x.unwrap()
        }
    };
}

lint!(allow);
