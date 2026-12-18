//! The section 12 conformance vectors in `spec/vectors/api` (invariant
//! API-2) and one runner for them, shared by every backend's tests: the
//! simulator and real nodes over TCP in `kouneli-runner`, and browser nodes
//! through `kounelid`'s gateway in this crate's own browser test (D142).
//! Dev-only.
//!
//! The files are built in, so a runner compiled to WebAssembly needs no
//! file system. A backend gives a [`Harness`]; [`run`] reads a case's steps
//! and checks each against it, returning the first mismatch as an error.
//! Only [`Harness::destination`] and [`Harness::settle`] wait, so only they
//! are futures: a backend that can block may finish them at once, and
//! [`ready`] then runs a case to its end.

mod announces;
mod groups;
mod model;
mod parse;
mod run;

pub use model::{Case, Payload, Step};
pub use run::{Harness, drain, drain_announces, ready, run};

/// Every vector file, by name, in name order. A test checks the list
/// against `spec/vectors/api`.
pub const FILES: [(&str, &str); 6] = [
    (
        "announce-data.toml",
        include_str!("../../../spec/vectors/api/announce-data.toml"),
    ),
    (
        "groups.toml",
        include_str!("../../../spec/vectors/api/groups.toml"),
    ),
    (
        "hold.toml",
        include_str!("../../../spec/vectors/api/hold.toml"),
    ),
    (
        "inbound-bounded.toml",
        include_str!("../../../spec/vectors/api/inbound-bounded.toml"),
    ),
    (
        "payload-limit.toml",
        include_str!("../../../spec/vectors/api/payload-limit.toml"),
    ),
    (
        "subscribe-and-peers.toml",
        include_str!("../../../spec/vectors/api/subscribe-and-peers.toml"),
    ),
];

/// The cases in the file `name`.
///
/// # Errors
///
/// If there is no such file, or it isn't a valid vector file: any key the
/// vectors' README doesn't define is refused, so a misspelt one can't make
/// a case skip what it meant to test.
pub fn cases_in(name: &str) -> Result<Vec<Case>, String> {
    let (_, text) = FILES
        .iter()
        .find(|(file, _)| *file == name)
        .ok_or_else(|| format!("no vector file {name}"))?;
    parse::file(text).map_err(|error| format!("{name}: {error}"))
}

/// The cases in vector-file text `text`, for a runner's own vectors.
///
/// # Errors
///
/// As [`cases_in`].
pub fn cases_from(text: &str) -> Result<Vec<Case>, String> {
    parse::file(text)
}

/// Every case in every file, files in name order.
///
/// # Errors
///
/// As [`cases_in`].
pub fn cases() -> Result<Vec<Case>, String> {
    let mut all = Vec::new();
    for (name, _) in FILES {
        all.extend(cases_in(name)?);
    }
    Ok(all)
}
