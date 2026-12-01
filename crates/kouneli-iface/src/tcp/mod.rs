//! The TCP driver (decision register D27, D28): framed packets over one
//! connection per interface.
//!
//! Accepted connections are untrusted: the acceptor holds a bounded number,
//! a bounded number from any one address or IPv6 site (ADR 0017), and closes
//! one that sends no valid frame for a while. A full acceptor evicts from its
//! most crowded network group for a newcomer whose group, with it, would
//! still hold fewer (D122), and it may keep slots for listed peers, whom it
//! never evicts (ADR 0017 decision 3). Dialled connections are the node's own choice, so they have no idle timeout and use TCP keepalive
//! instead. Either way a peer that stops reading is closed after the write
//! timeout. Listeners bind only the addresses given (D12).
//!
//! Every function here spawns tasks on the caller's Tokio runtime, and
//! panics outside one, as Tokio does.

mod checks;
mod peers;
mod slots;
#[cfg(test)]
mod tests;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{Instant, timeout};

use crate::driver::Uplink;
use crate::{Access, FrameDecoder, Interface, InterfaceKind, encode_frame};
use checks::Checks;
pub use checks::FAILED_CODES_BURST;
pub use peers::{PEERS_MAX, PeerList, PeerListError};
use slots::{Slot, Slots};

/// Largest read from a connection: bounds the frames one read yields.
const READ_LEN: usize = 4_096;

/// Longest wait honoured for any timeout: a day.
const MAX_WAIT: Duration = Duration::from_secs(86_400);

/// TCP driver settings. All *provisional*.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TcpConfig {
    /// How long an accepted connection may go without a valid frame.
    pub idle: Duration,
    /// How long one write may wait for the peer to read.
    pub write_timeout: Duration,
    /// How long dialling may take.
    pub connect_timeout: Duration,
    /// Connections an acceptor holds at once.
    pub max_connections: usize,
    /// Connections an acceptor holds from any one address. An IPv6 address
    /// counts by its /64 block, which one host usually holds whole.
    pub max_per_address: usize,
    /// Connections an acceptor holds from any one IPv6 /48, a site's usual
    /// allocation. IPv4 addresses have no site. As with the other limits, 0
    /// refuses every connection it covers: here, every IPv6 peer.
    pub max_per_site: usize,
    /// Peers an acceptor keeps slots for and never evicts.
    pub peers: Arc<PeerList>,
    /// Of `max_connections`, the slots only `peers` may use. With all of
    /// them kept, an acceptor takes listed peers only.
    pub kept_slots: usize,
    /// The access code every connection seals and opens with, dialled or
    /// accepted (spec §6, D132). A frame whose code doesn't check is
    /// dropped, counted, and doesn't keep an accepted connection from idling.
    /// Past [`FAILED_CODES_BURST`] such frames, then one a second, a
    /// connection's frames are dropped unchecked (D134).
    pub access: Option<Access>,
}

impl Default for TcpConfig {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(600),
            write_timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            max_connections: 16,
            max_per_address: 4,
            max_per_site: 8,
            peers: Arc::default(),
            kept_slots: 0,
            access: None,
        }
    }
}

/// Dials `addr` and returns the connection as interface `id`, with TCP
/// keepalive on and no idle timeout.
///
/// # Errors
///
/// Whatever connecting returns, or [`io::ErrorKind::TimedOut`] after
/// [`TcpConfig::connect_timeout`].
pub async fn connect_tcp(
    id: InterfaceId,
    addr: SocketAddr,
    config: TcpConfig,
) -> io::Result<Interface> {
    let socket = if addr.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    socket.set_keepalive(true)?;
    let stream = timeout(config.connect_timeout.min(MAX_WAIT), socket.connect(addr))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    Ok(start(id, stream, &config, None, None))
}

/// Listens on `addr`, one of the addresses configured (D12).
///
/// # Errors
///
/// Whatever binding returns.
pub async fn listen_tcp(addr: SocketAddr, config: TcpConfig) -> io::Result<TcpAcceptor> {
    Ok(TcpAcceptor {
        listener: TcpListener::bind(addr).await?,
        slots: Slots::new(
            config.max_connections,
            config.max_per_address,
            config.max_per_site,
        )
        .keeping(config.kept_slots, Arc::clone(&config.peers)),
        config,
    })
}

/// Accepts connections within [`TcpConfig::max_connections`],
/// [`TcpConfig::max_per_address`] and [`TcpConfig::max_per_site`], keeping
/// [`TcpConfig::kept_slots`] for [`TcpConfig::peers`].
#[derive(Debug)]
pub struct TcpAcceptor {
    listener: TcpListener,
    config: TcpConfig,
    slots: Slots,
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
    /// it as interface `id`. Connections past a limit are closed at once.
    /// When only the total is reached, or for an unlisted peer the slots not
    /// kept, the newest unlisted connection of the most crowded network group
    /// (IPv4 /16, IPv6 /32) is closed to make room, if the newcomer's group,
    /// with it, would hold fewer than that group holds now. A listed
    /// newcomer counts as a group of its own.
    ///
    /// # Errors
    ///
    /// Any accept error, such as a connection that failed while being
    /// accepted or running out of file descriptors. The caller waits a moment
    /// and accepts again.
    pub async fn accept(&self, id: InterfaceId) -> io::Result<Interface> {
        loop {
            let (stream, peer) = self.listener.accept().await?;
            let Some(slot) = self.slots.reserve(peer.ip()) else {
                drop(stream);
                continue;
            };
            return Ok(start(
                id,
                stream,
                &self.config,
                Some(self.config.idle),
                Some(slot),
            ));
        }
    }
}

/// Starts the reader and writer. Either one ending stops the other, which
/// closes the connection.
fn start(
    id: InterfaceId,
    stream: TcpStream,
    config: &TcpConfig,
    idle: Option<Duration>,
    slot: Option<Slot>,
) -> Interface {
    let (read, write) = stream.into_split();
    let (mut interface, uplink, outgoing) =
        Interface::with_access(id, InterfaceKind::Tcp, None, config.access.clone());
    let max_frame = MTU.saturating_add(config.access.as_ref().map_or(0, |a| a.code().code_len()));
    let closer = slot.as_ref().map(Slot::closer);
    let (reader_tx, reader_rx) = oneshot::channel();
    let writer = tokio::spawn(write_frames(
        write,
        outgoing,
        config.write_timeout,
        reader_rx,
    ));
    let reader = Reader {
        uplink,
        max_frame,
        checks: config.access.as_ref().map(|_| Checks::new(Instant::now())),
        idle,
        writer: writer.abort_handle(),
        _slot: slot,
    };
    let reader = tokio::spawn(reader.run(read)).abort_handle();
    let _ = reader_tx.send(reader.clone());
    if let Some(closer) = closer {
        closer.hold([writer.abort_handle(), reader.clone()]);
    }
    interface.hold([writer.abort_handle(), reader]);
    interface
}

/// Writes queued packets until the interface is dropped, a write fails, or
/// the peer doesn't read for `write_timeout`; then stops the reader.
async fn write_frames(
    mut write: OwnedWriteHalf,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
    write_timeout: Duration,
    reader: oneshot::Receiver<AbortHandle>,
) {
    let limit = write_timeout.min(MAX_WAIT);
    while let Some(packet) = outgoing.recv().await {
        match timeout(limit, write.write_all(&encode_frame(&packet))).await {
            Ok(Ok(())) => {}
            _ => break,
        }
    }
    let _ = timeout(limit, write.shutdown()).await;
    if let Ok(reader) = reader.await {
        reader.abort();
    }
}

struct Reader {
    uplink: Uplink,
    /// The longest frame: the MTU and the access code, if any.
    max_frame: usize,
    /// With an access code, what checking codes that fail may cost (D134).
    checks: Option<Checks>,
    idle: Option<Duration>,
    writer: AbortHandle,
    _slot: Option<Slot>,
}

impl Reader {
    /// Reads frames until the peer closes, errs, or (if accepted) sends no
    /// valid frame, with its access code checked, for the idle time; then
    /// stops the writer.
    async fn run(mut self, mut read: OwnedReadHalf) {
        let mut decoder = FrameDecoder::new(self.max_frame);
        let mut buf = vec![0_u8; READ_LEN];
        let idle = self.idle.map(|idle| idle.min(MAX_WAIT));
        let mut deadline = idle.map(after);
        loop {
            let Some(read_len) = read_some(&mut read, &mut buf, deadline).await else {
                break;
            };
            let Some(bytes) = buf.get(..read_len) else {
                break;
            };
            let dropped = decoder.dropped();
            let frames = decoder.push(bytes);
            self.uplink
                .bad_frames(decoder.dropped().saturating_sub(dropped));
            let packets: Vec<_> = frames
                .into_iter()
                .filter_map(|frame| self.open(frame))
                .collect();
            if !packets.is_empty() {
                deadline = idle.map(after);
            }
            if !packets
                .into_iter()
                .all(|packet| self.uplink.hand_up(packet))
            {
                break;
            }
        }
        self.writer.abort();
    }

    /// The packet in `frame` once its code checks, within what checking
    /// codes that fail may cost; otherwise `None`, counted (D134).
    fn open(&mut self, frame: Vec<u8>) -> Option<Vec<u8>> {
        let Some(checks) = &mut self.checks else {
            return self.uplink.open(frame);
        };
        if !checks.allow(Instant::now()) {
            self.uplink.refused_access();
            return None;
        }
        let opened = self.uplink.open(frame);
        if opened.is_none() {
            checks.failed();
        }
        opened
    }
}

/// The length of the next read, or `None` if the peer closed, the read
/// failed, or `deadline` passed first. With no deadline it waits for ever.
async fn read_some(
    read: &mut OwnedReadHalf,
    buf: &mut [u8],
    deadline: Option<Instant>,
) -> Option<usize> {
    let result = match deadline {
        Some(at) => timeout(at.saturating_duration_since(Instant::now()), read.read(buf))
            .await
            .ok()?,
        None => read.read(buf).await,
    };
    result.ok().filter(|&len| len > 0)
}

/// Now plus `wait`, which callers hold to [`MAX_WAIT`] so it can't overflow.
fn after(wait: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(wait).unwrap_or(now)
}
