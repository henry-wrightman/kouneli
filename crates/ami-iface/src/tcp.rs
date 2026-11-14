//! The TCP driver (decision register D27, D28): framed packets over one
//! connection per interface, an idle timeout, and an acceptor that holds a
//! bounded number of connections. Listeners bind only the addresses given
//! (D12).

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ami_types::InterfaceId;
use ami_types::limits::MTU;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio::time::{Instant, timeout};

use crate::driver::Uplink;
use crate::{FrameDecoder, Interface, InterfaceKind, encode_frame};

/// Largest read from a connection: bounds the frames one read yields.
const READ_LEN: usize = 4_096;

/// TCP driver settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcpConfig {
    /// How long a connection may go without a valid frame (*provisional*).
    pub idle: Duration,
    /// Connections an acceptor holds at once (*provisional*).
    pub max_connections: usize,
}

impl Default for TcpConfig {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(120),
            max_connections: 64,
        }
    }
}

/// Dials `addr` and returns the connection as interface `id`.
///
/// # Errors
///
/// Whatever connecting returns.
pub async fn connect_tcp(
    id: InterfaceId,
    addr: SocketAddr,
    config: TcpConfig,
) -> io::Result<Interface> {
    let stream = TcpStream::connect(addr).await?;
    Ok(start(id, stream, config, None))
}

/// Listens on `addr`, one of the addresses configured (D12).
///
/// # Errors
///
/// Whatever binding returns.
pub async fn listen_tcp(addr: SocketAddr, config: TcpConfig) -> io::Result<TcpAcceptor> {
    Ok(TcpAcceptor {
        listener: TcpListener::bind(addr).await?,
        config,
        live: Arc::new(AtomicUsize::new(0)),
    })
}

/// Accepts connections, at most [`TcpConfig::max_connections`] at once.
#[derive(Debug)]
pub struct TcpAcceptor {
    listener: TcpListener,
    config: TcpConfig,
    live: Arc<AtomicUsize>,
}

impl TcpAcceptor {
    /// The address listened on.
    ///
    /// # Errors
    ///
    /// Whatever the socket returns.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Waits for the next connection the acceptor has room for and returns
    /// it as interface `id`. Connections past the limit are closed at once.
    ///
    /// # Errors
    ///
    /// Whatever accepting returns.
    pub async fn accept(&self, id: InterfaceId) -> io::Result<Interface> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            if self.live.load(Ordering::Acquire) >= self.config.max_connections {
                drop(stream);
                continue;
            }
            self.live.fetch_add(1, Ordering::AcqRel);
            let slot = Slot(Arc::clone(&self.live));
            return Ok(start(id, stream, self.config, Some(slot)));
        }
    }
}

/// One of an acceptor's connections, given back when the reader stops.
#[derive(Debug)]
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn start(id: InterfaceId, stream: TcpStream, config: TcpConfig, slot: Option<Slot>) -> Interface {
    let (read, write) = stream.into_split();
    let (mut interface, uplink, outgoing) = Interface::new(id, InterfaceKind::Tcp, None);
    let writer = tokio::spawn(write_frames(write, outgoing)).abort_handle();
    let reader = tokio::spawn(read_frames(read, uplink, config.idle, writer.clone(), slot));
    interface.hold([writer, reader.abort_handle()]);
    interface
}

async fn write_frames(mut write: OwnedWriteHalf, mut outgoing: mpsc::Receiver<Vec<u8>>) {
    while let Some(packet) = outgoing.recv().await {
        if write.write_all(&encode_frame(&packet)).await.is_err() {
            break;
        }
    }
    let _ = write.shutdown().await;
}

/// Reads frames until the peer closes, errs, or sends no valid frame for
/// `idle`; then stops the writer, which closes the connection.
async fn read_frames(
    mut read: OwnedReadHalf,
    uplink: Uplink,
    idle: Duration,
    writer: AbortHandle,
    _slot: Option<Slot>,
) {
    let mut decoder = FrameDecoder::new(MTU);
    let mut buf = vec![0_u8; READ_LEN];
    let mut deadline = after(idle);
    loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        let read_len = match timeout(wait, read.read(&mut buf)).await {
            Ok(Ok(len)) if len > 0 => len,
            _ => break,
        };
        let Some(bytes) = buf.get(..read_len) else {
            break;
        };
        if !take(&mut decoder, bytes, &uplink, &mut deadline, idle) {
            break;
        }
    }
    writer.abort();
}

/// Decodes `bytes` and hands up each frame. Returns false once the interface
/// is gone.
fn take(
    decoder: &mut FrameDecoder,
    bytes: &[u8],
    uplink: &Uplink,
    deadline: &mut Instant,
    idle: Duration,
) -> bool {
    let dropped = decoder.dropped();
    let frames = decoder.push(bytes);
    uplink.bad_frames(decoder.dropped().saturating_sub(dropped));
    for frame in frames {
        *deadline = after(idle);
        if !uplink.deliver(frame) {
            return false;
        }
    }
    true
}

/// Longest idle wait honoured: a day.
const MAX_IDLE: Duration = Duration::from_secs(86_400);

/// Now plus `wait`, which is held to [`MAX_IDLE`] so it can't overflow.
fn after(wait: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(wait.min(MAX_IDLE)).unwrap_or(now)
}
