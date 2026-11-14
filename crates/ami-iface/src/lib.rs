//! Interface drivers: TCP, UDP, RNode serial or Bluetooth (spec §7,
//! decision register D27).
//!
//! So far, the parts that do no I/O: TCP stream framing, what each interface
//! carries, and UDP datagram checks. The Tokio drivers follow (D1), and radio
//! limits come with RNode.

mod framing;
mod kind;

pub use framing::{FrameDecoder, encode_frame};
pub use kind::{IfaceError, InterfaceKind, datagram};
