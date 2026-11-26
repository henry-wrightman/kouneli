//! Interface drivers: TCP, UDP, RNode serial or Bluetooth, KISS TNCs (spec §7,
//! decision register D27).
//!
//! Bluetooth LE moves TCP's framing in chunks that Kotlin carries over GATT
//! (ADR 0007).
//!
//! TCP stream framing, what each interface carries and UDP datagram checks
//! do no I/O (D27). The TCP and UDP drivers run on the caller's Tokio runtime
//! (D1, D28), and only `kounelid` uses them: no Tokio type reaches `kouneli-core`
//! (ADR 0003). Radio limits and the transmit gate do no I/O either (D53),
//! so radio drivers and `kouneli-sim` share them (ADR 0015).

mod bluetooth;
mod driver;
mod framing;
mod kind;
pub mod kiss;
pub mod radio;
pub mod rnode;
#[cfg(all(feature = "serial", unix))]
pub mod serial;
mod tcp;
mod timed_read;
mod udp;

pub use bluetooth::{
    BluetoothConfig, BluetoothLink, BluetoothLinks, CHUNK_MAX, CHUNK_MIN, Chunker,
};
pub use driver::{Interface, InterfaceStats, QUEUE_LEN};
pub use framing::{FrameDecoder, Framing, encode_frame};
pub use kind::{IfaceError, InterfaceKind, datagram};
pub use kouneli_types::InterfaceId;
pub use tcp::{TcpAcceptor, TcpConfig, connect_tcp, listen_tcp};
pub use udp::open_udp;
