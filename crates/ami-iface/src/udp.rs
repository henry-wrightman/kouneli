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

use ami_types::InterfaceId;
use ami_types::limits::MTU;
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::time::sleep;

use crate::driver::Uplink;
use crate::{Interface, InterfaceKind, datagram};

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
    let socket = UdpSocket::bind(bind).await?;
    socket.set_broadcast(true)?;
    let socket = Arc::new(socket);
    let local = socket.local_addr()?;
    let (mut interface, uplink, outgoing) = Interface::new(id, InterfaceKind::Udp, Some(local));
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

/// Reads datagrams until the interface is dropped or the socket fails
/// [`MAX_ERRORS`] times in a row, waiting a little longer after each.
async fn read_datagrams(socket: Arc<UdpSocket>, uplink: Uplink) {
    let mut buf = vec![0_u8; MTU.saturating_add(1)];
    let mut errors = 0_u32;
    loop {
        let Ok((len, _)) = socket.recv_from(&mut buf).await else {
            uplink.bad_frames(1);
            errors = errors.saturating_add(1);
            if errors >= MAX_ERRORS {
                return;
            }
            sleep(Duration::from_millis(u64::from(errors).saturating_mul(10))).await;
            continue;
        };
        errors = 0;
        let Some(bytes) = buf.get(..len) else {
            continue;
        };
        match datagram(bytes) {
            Ok(packet) => {
                if !uplink.deliver(packet.to_vec()) {
                    return;
                }
            }
            Err(_) => uplink.bad_frames(1),
        }
    }
}
