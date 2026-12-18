//! The browser node's JavaScript bindings (ADR 0014 decision 5, D140):
//! `kouneli-wasm`'s node and spec §12's API through `wasm-bindgen`, with
//! promises where Rust awaits.
//!
//! - **Values.** Hashes and payloads are `Uint8Array`s, nothing else;
//!   classes and delivery states lowercase strings (`"control"`,
//!   `"delivered"`); counts numbers. A number passed in must be whole.
//! - **Errors** are `Error`s whose `kind` is the error in snake case, as
//!   the API vectors write it (`"payload_too_large"`), with `max` or
//!   `class` where §12 gives one. A call that returns a promise rejects
//!   with one rather than throwing.
//! - **Lifetime.** The network, and each stream and receipt, keeps its
//!   node running, so a page may let the node object go. The node stops
//!   on `shutdown()`, or once it and everything from it are freed, by
//!   `free()` or by the garbage collector.
//!
//! The JavaScript, written by `wasm-bindgen` from this crate, is tested
//! under Node by `just js-test`.

#[cfg_attr(
    all(not(target_arch = "wasm32"), not(test)),
    expect(
        dead_code,
        reason = "only the WebAssembly bindings and the tests use it"
    )
)]
mod kinds;

#[cfg(target_arch = "wasm32")]
mod js;

#[cfg(target_arch = "wasm32")]
pub use js::{
    KouneliAnnounces, KouneliGroupReceipt, KouneliInbound, KouneliNetwork, KouneliNode,
    KouneliReceipt,
};
