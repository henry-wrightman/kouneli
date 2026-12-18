//! The browser node (spec §14, ADR 0014): `kouneli-node`'s engine on the
//! page's event loop, connected to a gateway node over a WebSocket.
//!
//! A browser runs a node of its own, with its own identity, so messages are
//! encrypted end to end as they are everywhere else. Its one interface is a
//! WebSocket to a gateway, an `kounelid` with `--gateway`, which relays for
//! it. It doesn't relay for others.
//!
//! `BrowserNode` starts one, with an identity for this page load, and
//! hands out the section 12 API as a [`BrowserNetwork`]. The JavaScript
//! bindings are `kouneli-js` (D140); kept keys and the Web Lock come later
//! (ADR 0014 decision 5).
//!
//! Only WebAssembly has the browser's APIs. Natively the crate is its
//! driver's rules, which its tests run.

// Natively only the tests use the driver: the page's event loop runs it.
#[cfg_attr(
    all(not(target_arch = "wasm32"), not(test)),
    expect(dead_code, reason = "run by the browser's event loop, in `web`")
)]
mod drive;
mod handle;
#[cfg_attr(
    all(not(target_arch = "wasm32"), not(test)),
    expect(dead_code, reason = "raised by the browser's callbacks, in `web`")
)]
mod signal;
#[cfg(target_arch = "wasm32")]
mod web;

pub use drive::ConnectionState;
pub use handle::BrowserNetwork;
#[cfg(target_arch = "wasm32")]
pub use web::{BrowserNode, ConnectError, StartError};
