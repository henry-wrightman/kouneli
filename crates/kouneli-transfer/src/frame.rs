//! Frames on an Kouneli link (decision register D26, D137). Every link message starts
//! with a frame byte; the layout is Kouneli's own.
//!
//! | Byte | Frame | Then |
//! | --- | --- | --- |
//! | 0x00 | Application message | the message, at most 408 bytes |
//! | 0x01 | Transfer start | 4-byte ID, 4-byte total size, 32-byte SHA-256 |
//! | 0x02 | Chunk | 4-byte ID, then 1 to 404 bytes |
//! | 0x03 | Abort, from the sender | 4-byte ID |
//! | 0x04 | Refusal, from the receiver | 4-byte ID |
//! | 0x05 | Receipt, from the receiver: the whole transfer arrived, checked and was queued (D137, D138) | 4-byte ID |
//! | 0x06 | Window, from the receiver: how far ahead the sender may send on the link (ADR 0020) | 2-byte span |
//!
//! Numbers are big-endian. Parsing is exact: no trailing bytes, no empty
//! chunks, nothing longer than a channel message allows.

use kouneli_crypto::SHA256_LEN;
use kouneli_types::limits::CHANNEL_MDU;

use crate::TransferError;

/// Largest application message on a link: a channel message less the frame
/// byte. What `max_payload` reports for a peer reached over a link.
pub const MESSAGE_MDU: usize = CHANNEL_MDU - 1;

/// Largest chunk: a channel message less the frame byte and the ID.
pub const CHUNK_LEN: usize = CHANNEL_MDU - 5;

/// Length of a start frame.
pub const START_LEN: usize = 1 + 4 + 4 + SHA256_LEN;

const MESSAGE: u8 = 0x00;
const START: u8 = 0x01;
const CHUNK: u8 = 0x02;
const ABORT: u8 = 0x03;
const REFUSE: u8 = 0x04;
const RECEIVED: u8 = 0x05;
const WINDOW: u8 = 0x06;

/// One frame, borrowing its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame<'a> {
    /// An application message.
    Message(&'a [u8]),
    /// A transfer's first frame: its ID, total size and payload hash.
    Start {
        /// The sender's ID for the transfer.
        id: u32,
        /// The payload's size in bytes.
        total: u32,
        /// SHA-256 of the whole payload.
        hash: [u8; SHA256_LEN],
    },
    /// The next bytes of a transfer.
    Chunk {
        /// The transfer.
        id: u32,
        /// Its next bytes, never empty.
        data: &'a [u8],
    },
    /// The sender abandons a transfer.
    Abort {
        /// The transfer.
        id: u32,
    },
    /// The receiver refuses or drops a transfer.
    Refuse {
        /// The transfer.
        id: u32,
    },
    /// The receiver has the whole transfer, checked against its hash, and
    /// queued it for its application (D137, D138).
    Received {
        /// The transfer.
        id: u32,
    },
    /// How far ahead of its oldest unacknowledged message the receiver
    /// takes the sender's messages on the link (ADR 0020).
    Window {
        /// The span, in messages.
        span: u16,
    },
}

impl<'a> Frame<'a> {
    /// Parses a frame.
    ///
    /// # Errors
    ///
    /// [`TransferError::Malformed`] for an unknown frame byte, a wrong
    /// length, an empty chunk or anything longer than a channel message.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, TransferError> {
        if bytes.len() > CHANNEL_MDU {
            return Err(TransferError::Malformed);
        }
        let (&kind, rest) = bytes.split_first().ok_or(TransferError::Malformed)?;
        if kind == MESSAGE {
            return Ok(Self::Message(rest));
        }
        if kind == WINDOW {
            let span: [u8; 2] = rest.try_into().map_err(|_| TransferError::Malformed)?;
            return Ok(Self::Window {
                span: u16::from_be_bytes(span),
            });
        }
        let (id, rest) = rest
            .split_first_chunk::<4>()
            .ok_or(TransferError::Malformed)?;
        let id = u32::from_be_bytes(*id);
        match (kind, rest.len()) {
            (START, _) => parse_start(id, rest),
            (CHUNK, 1..) => Ok(Self::Chunk { id, data: rest }),
            (ABORT, 0) => Ok(Self::Abort { id }),
            (REFUSE, 0) => Ok(Self::Refuse { id }),
            (RECEIVED, 0) => Ok(Self::Received { id }),
            _ => Err(TransferError::Malformed),
        }
    }

    /// The frame's bytes, which always fit a channel message.
    ///
    /// # Errors
    ///
    /// [`TransferError::TooLarge`] for a message over [`MESSAGE_MDU`] bytes,
    /// and [`TransferError::Malformed`] for a chunk that is empty or over
    /// [`CHUNK_LEN`] bytes.
    pub fn encode(&self) -> Result<Vec<u8>, TransferError> {
        match self {
            Self::Message(message) if message.len() > MESSAGE_MDU => {
                return Err(TransferError::TooLarge { max: MESSAGE_MDU });
            }
            Self::Chunk { data, .. } if data.is_empty() || data.len() > CHUNK_LEN => {
                return Err(TransferError::Malformed);
            }
            _ => {}
        }
        let mut out = Vec::new();
        match self {
            Self::Message(message) => {
                out.push(MESSAGE);
                out.extend_from_slice(message);
            }
            Self::Start { id, total, hash } => {
                out.push(START);
                out.extend_from_slice(&id.to_be_bytes());
                out.extend_from_slice(&total.to_be_bytes());
                out.extend_from_slice(hash);
            }
            Self::Chunk { id, data } => {
                out.push(CHUNK);
                out.extend_from_slice(&id.to_be_bytes());
                out.extend_from_slice(data);
            }
            Self::Abort { id } => {
                out.push(ABORT);
                out.extend_from_slice(&id.to_be_bytes());
            }
            Self::Refuse { id } => {
                out.push(REFUSE);
                out.extend_from_slice(&id.to_be_bytes());
            }
            Self::Received { id } => {
                out.push(RECEIVED);
                out.extend_from_slice(&id.to_be_bytes());
            }
            Self::Window { span } => {
                out.push(WINDOW);
                out.extend_from_slice(&span.to_be_bytes());
            }
        }
        Ok(out)
    }
}

fn parse_start(id: u32, rest: &[u8]) -> Result<Frame<'_>, TransferError> {
    let (total, hash) = rest
        .split_first_chunk::<4>()
        .ok_or(TransferError::Malformed)?;
    let hash: [u8; SHA256_LEN] = hash.try_into().map_err(|_| TransferError::Malformed)?;
    Ok(Frame::Start {
        id,
        total: u32::from_be_bytes(*total),
        hash,
    })
}

/// An application message framed for a link.
///
/// # Errors
///
/// [`TransferError::TooLarge`] above [`MESSAGE_MDU`] bytes: send it as a
/// transfer instead.
pub fn message(bytes: &[u8]) -> Result<Vec<u8>, TransferError> {
    Frame::Message(bytes).encode()
}
