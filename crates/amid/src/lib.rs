//! Ami's daemon and the node runner (spec §14, decision register D11, D33).
//!
//! [`Node`] drives the `ami-node` engine on the caller's Tokio runtime over
//! `ami-iface` interfaces, and hands out the section 12 API. Applications
//! such as Kizuna link it in-process (D11); the daemon uses the same runner.

pub mod cli;
mod clock;
pub mod commands;
mod connect;
pub mod control;
pub mod daemon;
mod drive;
mod handle;
pub mod keys;
mod node;

pub use handle::NetworkHandle;
pub use node::{Backend, Node, NodeOptions};
