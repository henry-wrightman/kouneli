//! The control socket (decision register D11, D36): the daemon's own user
//! asks for status, sends, and subscribes, over a Unix socket in the data
//! directory. Frames are a 2-byte length and a body whose first byte is its
//! kind.

mod client;
mod frame;
mod server;

pub use client::{Subscription, send, status, subscribe};
pub use frame::{FRAME_MAX, Request, Response};
pub(crate) use server::serve;

use std::fmt;
use std::io;

/// The socket's path in the data directory.
pub const SOCKET: &str = "control/socket";

/// Connections the daemon serves at once; one more is closed at once.
pub const CONNECTIONS_MAX: usize = 8;

/// Why a control request failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControlError {
    /// The socket couldn't be reached, read or written.
    Io(io::ErrorKind),
    /// A frame wasn't one the other side should send.
    Malformed,
    /// The daemon refused, and said why.
    Refused(String),
    /// The payload can't fit in a control frame, let alone a packet.
    TooLarge,
}

impl From<io::Error> for ControlError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "control socket: {kind}"),
            Self::Malformed => f.write_str("control socket: unexpected frame"),
            Self::Refused(why) => write!(f, "refused: {why}"),
            Self::TooLarge => f.write_str("payload too large"),
        }
    }
}
