//! The UDP driver (decision register D27, D28): one packet per datagram,
//! read into a buffer one byte larger than the MTU so an oversized datagram
//! is seen and dropped rather than cut. The socket sends to the broadcast
//! address configured, and hears its own broadcasts; duplicate suppression
//! drops those (D20).

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use ami_types::InterfaceId;
use ami_types::limits::MTU;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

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

async fn read_datagrams(socket: Arc<UdpSocket>, uplink: Uplink) {
    let mut buf = vec![0_u8; MTU.saturating_add(1)];
    loop {
        let Ok((len, _)) = socket.recv_from(&mut buf).await else {
            continue;
        };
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
