//! The browser gateway's side of the WebSocket (spec §7, ADR 0014, D81):
//! the listener browsers connect to, and each connection, one Kouneli
//! packet per binary message. The server side is written here, since no
//! WebSocket library fits the deny policy (D81): a strict, bounded reader
//! for the upgrade request and a frame codec, each with a fuzz target.
//!
//! So far, the handshake (D113): [`read_upgrade`] reads a browser's request,
//! allowed by its [`Origins`], and answers it. Then the frames (D114):
//! [`read_frame`] reads a browser's, and [`Frame::encode`] writes the
//! gateway's.

mod base64;
mod frame;
mod handshake;
mod origins;

pub use frame::{FRAME_MAX, Fault, Frame, read_frame};
pub use handshake::{HEADERS_MAX, REQUEST_MAX, Refusal, Upgrade, read_upgrade};
pub use origins::{ORIGINS_MAX, Origins, OriginsError};
