//! The UDP driver (decision register D27, D28): one packet per datagram,
//! read into a buffer one byte larger than the MTU so an oversized datagram
//! is seen and dropped rather than cut. The socket sends to the broadcast
//! address configured. To hear other nodes' broadcasts it must be bound to
//! the unspecified address, and it then hears its own too (D28).
//!
//! Spawns tasks on the caller's Tokio runtime, and panics outside one.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::ACCESS_CODE_MAX;
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::time::sleep;

use crate::driver::Uplink;
use crate::{Access, Interface, InterfaceKind, datagram};

/// Opens a UDP socket on `bind`, sending to `broadcast`, as interface `id`.
///
/// # Errors
///
/// Whatever binding or enabling broadcast returns.
pub async fn open_udp(
    id: InterfaceId,
    bind: SocketAddr,
    broadcast: SocketAddr,
) -> io::Result<Interface> {
    open_udp_with(id, bind, broadcast, None).await
}

/// As [`open_udp`], sealing every datagram sent and opening every one
/// received with `access`, if given (spec §6, D132).
///
/// # Errors
///
/// Whatever binding or enabling broadcast returns.
pub async fn open_udp_with(
    id: InterfaceId,
    bind: SocketAddr,
    broadcast: SocketAddr,
    access: Option<Access>,
) -> io::Result<Interface> {
    let socket = UdpSocket::bind(bind).await?;
    socket.set_broadcast(true)?;
    let socket = Arc::new(socket);
    let local = socket.local_addr()?;
    let (mut interface, uplink, outgoing) =
        Interface::with_access(id, InterfaceKind::Udp, Some(local), access);
    let writer = tokio::spawn(send_datagrams(Arc::clone(&socket), broadcast, outgoing));
    let reader = tokio::spawn(read_datagrams(socket, uplink));
    interface.hold([writer.abort_handle(), reader.abort_handle()]);
    Ok(interface)
}

async fn send_datagrams(
    socket: Arc<UdpSocket>,
    broadcast: SocketAddr,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
) {
    while let Some(packet) = outgoing.recv().await {
        // A datagram that can't be sent now is lost, as on any broadcast.
        let _ = socket.send_to(&packet, broadcast).await;
    }
}

/// Receive errors in a row after which the socket counts as broken.
const MAX_ERRORS: u32 = 16;

/// Errors in a row, and how long to wait after each.
#[derive(Debug, Default)]
struct Backoff {
    errors: u32,
}

impl Backoff {
    /// Records an error: how long to wait, or `None` once there have been
    /// [`MAX_ERRORS`] in a row.
    fn failed(&mut self) -> Option<Duration> {
        self.errors = self.errors.saturating_add(1);
        (self.errors < MAX_ERRORS)
            .then(|| Duration::from_millis(u64::from(self.errors).saturating_mul(10)))
    }

    fn succeeded(&mut self) {
        self.errors = 0;
    }
}

/// Reads datagrams until the interface is dropped or the socket fails
/// [`MAX_ERRORS`] times in a row, waiting a little longer after each.
async fn read_datagrams(socket: Arc<UdpSocket>, uplink: Uplink) {
    // One byte past the longest coded datagram, so an oversized one shows.
    let mut buf = vec![0_u8; MTU.saturating_add(ACCESS_CODE_MAX).saturating_add(1)];
    let mut backoff = Backoff::default();
    loop {
        let Ok((len, _)) = socket.recv_from(&mut buf).await else {
            uplink.bad_frames(1);
            let Some(wait) = backoff.failed() else {
                return;
            };
            sleep(wait).await;
            continue;
        };
        backoff.succeeded();
        let Some(bytes) = buf.get(..len) else {
            continue;
        };
        let Some(packet) = uplink.open(bytes.to_vec()) else {
            continue;
        };
        if datagram(&packet).is_err() {
            uplink.bad_frames(1);
        } else if !uplink.hand_up(packet) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Backoff, MAX_ERRORS};

    #[test]
    fn errors_wait_longer_each_time_then_give_up() {
        let mut backoff = Backoff::default();
        for n in 1..MAX_ERRORS {
            let wait = Duration::from_millis(u64::from(n) * 10);
            assert_eq!(backoff.failed(), Some(wait), "{n}");
        }
        assert_eq!(backoff.failed(), None);
        backoff.succeeded();
        assert_eq!(backoff.failed(), Some(Duration::from_millis(10)));
    }
}
