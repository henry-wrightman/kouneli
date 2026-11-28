//! One browser's connection (spec §7, ADR 0014, D115): the handshake, then
//! one packet per binary message both ways.
//!
//! The reader takes the upgrade request within the handshake timeout, then
//! frames. It hands packets up, answers pings, echoes a close, and closes
//! with a fault's code, or when no valid frame comes for the idle time. The
//! writer sends queued packets, and a ping on a fixed schedule whether or
//! not packets flow, so a browser's pongs keep the connection open. Either
//! one ending stops the other, which closes the connection; so does a
//! browser that doesn't read for the write timeout.

use std::sync::Arc;
use std::time::Duration;

use kouneli_iface::{Interface, InterfaceKind, Uplink, datagram};
use kouneli_types::InterfaceId;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{Instant, timeout, timeout_at};

use crate::listener::Slot;
use crate::{Frame, Origins, WsConfig, read_frame, read_upgrade};

/// Largest read from a connection: more than a frame, less than a request.
const READ_LEN: usize = 1_024;

/// Longest wait honoured for any timeout: a day.
const MAX_WAIT: Duration = Duration::from_secs(86_400);

/// The sending half, shared by the writer and the reader's answers.
type Half = Arc<Mutex<OwnedWriteHalf>>;

/// Starts the reader and the writer of an accepted connection.
pub(crate) fn start(
    id: InterfaceId,
    stream: TcpStream,
    origins: Arc<Origins>,
    config: WsConfig,
    slot: Slot,
) -> Interface {
    let (mut interface, uplink, outgoing) = Interface::driven(id, InterfaceKind::WebSocket);
    let (half_tx, half_rx) = oneshot::channel();
    let (reader_tx, reader_rx) = oneshot::channel();
    let writer = tokio::spawn(write_packets(half_rx, outgoing, config, reader_rx));
    let reader = Reader {
        uplink,
        config,
        writer: writer.abort_handle(),
        _slot: slot,
    };
    let reader = tokio::spawn(reader.run(stream, origins, half_tx)).abort_handle();
    let _ = reader_tx.send(reader.clone());
    interface.hold([writer.abort_handle(), reader]);
    interface
}

/// Once upgraded, writes queued packets and pings until the interface is
/// dropped or a write fails; then stops the reader.
async fn write_packets(
    half: oneshot::Receiver<Half>,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
    config: WsConfig,
    reader: oneshot::Receiver<AbortHandle>,
) {
    if let Ok(half) = half.await {
        let every = config.ping_every.min(MAX_WAIT);
        let mut ping_at = after(every);
        loop {
            // A ping that's due goes first: a backlog of packets, always
            // ready, would otherwise put it off for ever.
            let frame = if Instant::now() >= ping_at {
                ping_at = after(every);
                Frame::Ping(Vec::new())
            } else {
                match timeout_at(ping_at, outgoing.recv()).await {
                    Ok(Some(packet)) => Frame::Packet(packet),
                    Ok(None) => break,
                    Err(_) => continue,
                }
            };
            if !send(&half, &frame, config.write_timeout).await {
                break;
            }
        }
    }
    if let Ok(reader) = reader.await {
        reader.abort();
    }
}

struct Reader {
    uplink: Uplink,
    config: WsConfig,
    writer: AbortHandle,
    _slot: Slot,
}

impl Reader {
    /// Upgrades the connection, hands the writer its half, and reads frames
    /// until the connection should close; then stops the writer.
    async fn run(self, mut stream: TcpStream, origins: Arc<Origins>, half: oneshot::Sender<Half>) {
        if let Some(pending) = self.upgrade(&mut stream, &origins).await {
            let (mut read, write) = stream.into_split();
            let write = Arc::new(Mutex::new(write));
            let _ = half.send(Arc::clone(&write));
            self.frames(&mut read, &write, pending).await;
            let shutdown = async { write.lock().await.shutdown().await };
            let _ = timeout(self.config.write_timeout.min(MAX_WAIT), shutdown).await;
        }
        self.writer.abort();
    }

    /// Reads the upgrade request and answers it: the bytes after the request
    /// if it was taken, or `None` once refused, timed out or closed.
    async fn upgrade(&self, stream: &mut TcpStream, origins: &Origins) -> Option<Vec<u8>> {
        let deadline = after(self.config.handshake_timeout.min(MAX_WAIT));
        let limit = self.config.write_timeout.min(MAX_WAIT);
        let mut head = Vec::new();
        let mut buf = [0; READ_LEN];
        loop {
            match read_upgrade(&head, origins) {
                Ok(Some((upgrade, len))) => {
                    let response = upgrade.response();
                    timeout(limit, stream.write_all(&response))
                        .await
                        .ok()?
                        .ok()?;
                    return head.get(len..).map(<[u8]>::to_vec);
                }
                Ok(None) => {
                    let len = read_some(stream, &mut buf, deadline).await?;
                    head.extend(buf.get(..len)?);
                }
                Err(refusal) => {
                    self.uplink.bad_frames(1);
                    let answer = async {
                        stream.write_all(refusal.response()).await?;
                        stream.shutdown().await
                    };
                    let _ = timeout(limit, answer).await;
                    return None;
                }
            }
        }
    }

    /// Reads frames, starting with `pending`, until the browser closes,
    /// faults, or sends no valid packet or pong for the idle time, or the
    /// interface is gone.
    async fn frames(&self, read: &mut OwnedReadHalf, half: &Half, mut pending: Vec<u8>) {
        let idle = self.config.idle.min(MAX_WAIT);
        let mut deadline = after(idle);
        let mut buf = [0; READ_LEN];
        loop {
            match read_frame(&pending) {
                Ok(Some((frame, len))) => {
                    pending = pending.get(len..).unwrap_or_default().to_vec();
                    match self.answer(frame, half).await {
                        Some(true) => deadline = after(idle),
                        Some(false) => {}
                        None => return,
                    }
                }
                Ok(None) => {
                    let Some(len) = read_some(read, &mut buf, deadline).await else {
                        return;
                    };
                    pending.extend(buf.get(..len).unwrap_or_default());
                }
                Err(fault) => {
                    self.uplink.bad_frames(1);
                    self.close(half, Some(fault.code())).await;
                    return;
                }
            }
        }
    }

    /// Acts on one frame: `None` once the connection should close, or else
    /// whether the frame shows the browser is there, as a valid packet or a
    /// pong does (ADR 0014).
    async fn answer(&self, frame: Frame, half: &Half) -> Option<bool> {
        let limit = self.config.write_timeout;
        match frame {
            Frame::Packet(packet) if datagram(&packet).is_err() => {
                self.uplink.bad_frames(1);
                Some(false)
            }
            Frame::Packet(packet) => self.uplink.deliver(packet).then_some(true),
            Frame::Ping(data) => send(half, &Frame::Pong(data), limit).await.then_some(false),
            Frame::Pong(_) => Some(true),
            Frame::Close(code) => {
                self.close(half, code).await;
                None
            }
        }
    }

    /// Sends a close once the writer's frame is out, stopping the writer
    /// first so nothing follows the close (RFC 6455 §5.5.1), and shuts the
    /// connection.
    async fn close(&self, half: &Half, code: Option<u16>) {
        let bytes = Frame::Close(code).encode().unwrap_or_default();
        let close = async {
            let mut half = half.lock().await;
            self.writer.abort();
            half.write_all(&bytes).await?;
            half.shutdown().await
        };
        let _ = timeout(self.config.write_timeout.min(MAX_WAIT), close).await;
    }
}

/// Writes `frame` whole within `limit`: false if it couldn't.
async fn send(half: &Half, frame: &Frame, limit: Duration) -> bool {
    let Some(bytes) = frame.encode() else {
        return false;
    };
    let write = async { half.lock().await.write_all(&bytes).await };
    matches!(timeout(limit.min(MAX_WAIT), write).await, Ok(Ok(())))
}

/// The length of the next read, or `None` if the peer closed, the read
/// failed, or `deadline` passed first.
async fn read_some<R: AsyncRead + Unpin>(
    read: &mut R,
    buf: &mut [u8],
    deadline: Instant,
) -> Option<usize> {
    let result = timeout_at(deadline, read.read(buf)).await.ok()?;
    result.ok().filter(|&len| len > 0)
}

/// Now plus `wait`, which callers hold to [`MAX_WAIT`] so it can't overflow.
fn after(wait: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(wait).unwrap_or(now)
}
