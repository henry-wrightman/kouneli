//! One Bluetooth LE connection's chunks, for Kotlin's GATT code (ADR 0007):
//! Kotlin moves opaque bytes and parses nothing. No callbacks: Kotlin pushes
//! what the peer sent and pulls what to write.

use kouneli_iface::{BluetoothLink, IfaceError};

use crate::types::KouneliError;

/// A Bluetooth LE connection's link to the node. Disconnect it when the
/// connection drops; the node closes it after ten minutes with no valid
/// frame.
#[derive(uniffi::Object)]
pub struct KouneliBluetoothLink(pub(crate) BluetoothLink);

#[uniffi::export]
impl KouneliBluetoothLink {
    /// A chunk the peer wrote or notified. Malformed frames are dropped and
    /// counted, not reported.
    ///
    /// # Errors
    ///
    /// [`KouneliError::InvalidInput`] for a chunk over 512 bytes, and
    /// [`KouneliError::Closed`] once the link has closed.
    pub fn push(&self, chunk: Vec<u8>) -> Result<(), KouneliError> {
        self.0.push(&chunk).map_err(|error| match error {
            IfaceError::Closed => KouneliError::Closed,
            other => KouneliError::invalid(other),
        })
    }

    /// The next chunk to write to the peer, waiting for one; `None` once the
    /// link has closed.
    pub async fn pull(&self) -> Option<Vec<u8>> {
        self.0.pull().await
    }

    /// The largest chunk `pull` returns.
    pub fn chunk_size(&self) -> u32 {
        u32::try_from(self.0.chunk_size()).unwrap_or(u32::MAX)
    }

    /// Sets the largest chunk: the connection's ATT MTU less 3, once
    /// negotiated. Held to 20..=512.
    pub fn set_chunk_size(&self, size: u32) {
        self.0
            .set_chunk_size(usize::try_from(size).unwrap_or(usize::MAX));
    }

    /// Closes the link and its interface. Not `close`, which UniFFI gives
    /// every object in Kotlin to release it.
    pub fn disconnect(&self) {
        self.0.close();
    }
}
