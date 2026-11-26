//! The Bluetooth LE driver (ADR 0007): Kotlin owns the radio and moves
//! opaque chunks; Rust frames packets on each connection as on TCP (D27),
//! with the same strict decoder.
//!
//! Each connection is one point-to-point interface, unpaired and untrusted
//! like an accepted TCP connection (D28): at most a set number at once,
//! closed after a while with no valid frame. Chunks pushed in are decoded at
//! once, so Kotlin never buffers for Rust; frames for a full inbound queue
//! are dropped and counted, as on TCP. `push`, `pull` and `close` need no
//! runtime, so Kotlin can call them from its own threads; opening a link
//! spawns its idle timer on the caller's Tokio runtime.

mod chunks;

use std::future::poll_fn;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Poll;
use std::time::Duration;

use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, sleep_until};

pub use chunks::{CHUNK_MAX, CHUNK_MIN, Chunker};

use crate::driver::Uplink;
use crate::{FrameDecoder, IfaceError, Interface, InterfaceKind, encode_frame};

/// Longest idle time honoured: a day, so deadlines can't overflow.
const MAX_IDLE: Duration = Duration::from_secs(86_400);

/// Bluetooth driver settings. All *provisional* until measured on phones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BluetoothConfig {
    /// How long a link may go without a valid frame before it's closed.
    pub idle: Duration,
    /// Links open at once.
    pub max_links: usize,
}

impl Default for BluetoothConfig {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(600),
            max_links: 8,
        }
    }
}

/// Opens Bluetooth links, at most [`BluetoothConfig::max_links`] at once.
#[derive(Debug)]
pub struct BluetoothLinks {
    config: BluetoothConfig,
    open: Arc<AtomicUsize>,
}

impl BluetoothLinks {
    #[must_use]
    pub fn new(config: BluetoothConfig) -> Self {
        Self {
            config,
            open: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// An interface for one new connection, and the link Kotlin moves its
    /// chunks through; `None` when the most links are open. Spawns the
    /// link's idle timer, so it panics outside a Tokio runtime, as Tokio
    /// does.
    #[must_use]
    pub fn open(&self, id: InterfaceId) -> Option<(Interface, BluetoothLink)> {
        let max = self.config.max_links;
        self.open
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < max).then(|| n.saturating_add(1))
            })
            .ok()?;
        let (mut interface, uplink, outgoing) = Interface::new(id, InterfaceKind::Bluetooth, None);
        let shared = Arc::new(Shared {
            uplink: Mutex::new(Some(uplink)),
            decoder: Mutex::new(FrameDecoder::new(MTU)),
            outgoing: tokio::sync::Mutex::new(Outgoing {
                packets: outgoing,
                chunker: Chunker::default(),
            }),
            chunk_size: AtomicUsize::new(CHUNK_MIN),
            last_frame: Mutex::new(Instant::now()),
            closed: AtomicBool::new(false),
            closing: Notify::new(),
            slot: Mutex::new(Some(Slot(Arc::clone(&self.open)))),
        });
        let idle = self.config.idle.min(MAX_IDLE);
        let timer = tokio::spawn(close_when_idle(Arc::downgrade(&shared), idle));
        interface.hold([timer.abort_handle()]);
        Some((interface, BluetoothLink(shared)))
    }
}

/// One connection's chunks, as Kotlin sees them. Cheap to share.
#[derive(Debug)]
pub struct BluetoothLink(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    /// `None` once closed, which closes the interface.
    uplink: Mutex<Option<Uplink>>,
    decoder: Mutex<FrameDecoder>,
    outgoing: tokio::sync::Mutex<Outgoing>,
    chunk_size: AtomicUsize,
    last_frame: Mutex<Instant>,
    closed: AtomicBool,
    closing: Notify,
    slot: Mutex<Option<Slot>>,
}

#[derive(Debug)]
struct Outgoing {
    packets: mpsc::Receiver<Vec<u8>>,
    chunker: Chunker,
}

/// A place among the open links, given back when the link closes.
#[derive(Debug)]
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        let _ = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }
}

impl BluetoothLink {
    /// Takes a chunk the peer sent, decoding any frames it completes.
    ///
    /// # Errors
    ///
    /// [`IfaceError::TooLarge`] for a chunk over [`CHUNK_MAX`], and
    /// [`IfaceError::Closed`] once the link has closed.
    pub fn push(&self, chunk: &[u8]) -> Result<(), IfaceError> {
        if chunk.len() > CHUNK_MAX {
            return Err(IfaceError::TooLarge);
        }
        let uplink = lock(&self.0.uplink);
        let Some(up) = uplink.as_ref() else {
            return Err(IfaceError::Closed);
        };
        let frames = {
            let mut decoder = lock(&self.0.decoder);
            let dropped = decoder.dropped();
            let frames = decoder.push(chunk);
            up.bad_frames(decoder.dropped().saturating_sub(dropped));
            frames
        };
        if !frames.is_empty() {
            *lock(&self.0.last_frame) = Instant::now();
        }
        if frames.into_iter().all(|frame| up.deliver(frame)) {
            return Ok(());
        }
        drop(uplink);
        self.close();
        Err(IfaceError::Closed)
    }

    /// The next chunk to write to the peer, of at most
    /// [`BluetoothLink::chunk_size`] bytes; waits for one. `None` once the
    /// link has closed or the node has dropped the interface and every
    /// frame it queued has been pulled.
    pub async fn pull(&self) -> Option<Vec<u8>> {
        let mut closing = pin!(self.0.closing.notified());
        closing.as_mut().enable();
        let mut outgoing = self.0.outgoing.lock().await;
        loop {
            if self.0.closed.load(Ordering::Acquire) {
                return None;
            }
            if let Some(chunk) = outgoing.chunker.next_chunk(self.chunk_size()) {
                return Some(chunk);
            }
            let next = poll_fn(|cx| {
                if closing.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                outgoing.packets.poll_recv(cx).map(Some)
            });
            match next.await {
                Some(Some(packet)) => outgoing.chunker.start(encode_frame(&packet)),
                Some(None) => {
                    drop(outgoing);
                    self.close();
                    return None;
                }
                None => return None,
            }
        }
    }

    /// The largest chunk [`BluetoothLink::pull`] returns.
    #[must_use]
    pub fn chunk_size(&self) -> usize {
        self.0.chunk_size.load(Ordering::Relaxed)
    }

    /// Sets the largest chunk: the connection's ATT MTU less 3, once
    /// negotiated. Held to [`CHUNK_MIN`]..=[`CHUNK_MAX`].
    pub fn set_chunk_size(&self, size: usize) {
        let size = size.clamp(CHUNK_MIN, CHUNK_MAX);
        self.0.chunk_size.store(size, Ordering::Relaxed);
    }

    /// Closes the link and its interface. Pulls then return `None` and
    /// pushes fail. Kotlin should drop the connection.
    pub fn close(&self) {
        self.0.close();
    }
}

impl Shared {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        drop(lock(&self.uplink).take());
        drop(lock(&self.slot).take());
        self.closing.notify_waiters();
    }
}

/// Closes the link once it has gone `idle` without a valid frame. Holds the
/// link weakly, so it ends when the link goes.
async fn close_when_idle(link: Weak<Shared>, idle: Duration) {
    loop {
        let Some(due) = link.upgrade().map(|shared| deadline(&shared, idle)) else {
            return;
        };
        sleep_until(due).await;
        let Some(shared) = link.upgrade() else {
            return;
        };
        if deadline(&shared, idle) <= Instant::now() {
            shared.close();
            return;
        }
    }
}

/// When the link is next due to close: `idle` after its last valid frame.
fn deadline(shared: &Shared, idle: Duration) -> Instant {
    let last = *lock(&shared.last_frame);
    last.checked_add(idle).unwrap_or(last)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
