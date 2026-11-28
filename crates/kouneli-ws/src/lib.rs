//! The browser gateway's side of the WebSocket (spec §7, ADR 0014, D81):
//! the listener browsers connect to, and each connection, one Kouneli
//! packet per binary message. The server side is written here, since no
//! WebSocket library fits the deny policy (D81): a strict, bounded reader
//! for the upgrade request and a frame codec, each with a fuzz target.
//!
//! So far, the handshake (D113): [`read_upgrade`] reads a browser's request,
//! allowed by its [`Origins`], and answers it. Then the frames (D114):
//! [`read_frame`] reads a browser's, and [`Frame::encode`] writes the
//! gateway's. Then the listener (D115): [`listen_ws`] binds the address
//! configured, and [`WsAcceptor::accept`] hands each browser's connection
//! over as an [`kouneli_iface::Interface`], on the caller's Tokio runtime.

mod base64;
mod connection;
mod frame;
mod handshake;
mod listener;
mod origins;

pub use frame::{FRAME_MAX, Fault, Frame, read_frame};
pub use handshake::{HEADERS_MAX, REQUEST_MAX, Refusal, Upgrade, read_upgrade};
pub use listener::{CONNECTIONS_MAX, WsAcceptor, WsConfig, listen_ws};
pub use origins::{ORIGINS_MAX, Origins, OriginsError};
