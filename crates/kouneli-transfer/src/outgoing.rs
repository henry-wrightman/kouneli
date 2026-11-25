//! Sending a transfer (decision register D26): a start that states the size
//! and hash, then chunks in order. The link carries them as acknowledged
//! messages, so the caller takes the next frame only when the link's window
//! has room.

use kouneli_crypto::sha256;
use kouneli_types::limits::TRANSFER_BYTES_MAX;

use crate::{CHUNK_LEN, Frame, TransferError};

/// A transfer being sent.
#[derive(Debug)]
pub struct Outgoing {
    id: u32,
    payload: Vec<u8>,
    started: bool,
    sent: usize,
}

impl Outgoing {
    /// A transfer of `payload` under `id`, which the sender keeps unique among
    /// its transfers in progress on the link.
    ///
    /// # Errors
    ///
    /// [`TransferError::TooLarge`] above `TRANSFER_BYTES_MAX` bytes. Kouneli
    /// never truncates it (invariant API-1).
    pub fn new(id: u32, payload: Vec<u8>) -> Result<Self, TransferError> {
        if payload.len() > TRANSFER_BYTES_MAX {
            return Err(TransferError::TooLarge {
                max: TRANSFER_BYTES_MAX,
            });
        }
        Ok(Self {
            id,
            payload,
            started: false,
            sent: 0,
        })
    }

    /// The transfer's ID.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }

    /// Whether every frame has been taken.
    #[must_use]
    pub const fn is_done(&self) -> bool {
        self.started && self.sent >= self.payload.len()
    }

    /// The next frame to send: the start, then each chunk, then nothing.
    pub fn next_frame(&mut self) -> Option<Vec<u8>> {
        if !self.started {
            self.started = true;
            let total = u32::try_from(self.payload.len()).ok()?;
            let start = Frame::Start {
                id: self.id,
                total,
                hash: sha256(&self.payload),
            };
            return start.encode().ok();
        }
        let rest = self.payload.get(self.sent..)?;
        let data = rest.get(..CHUNK_LEN.min(rest.len()))?;
        if data.is_empty() {
            return None;
        }
        self.sent = self.sent.saturating_add(data.len());
        Frame::Chunk { id: self.id, data }.encode().ok()
    }
}
