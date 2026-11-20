//! Interface drivers: TCP, UDP, RNode serial or Bluetooth (spec §7,
//! decision register D27).
//!
//! Bluetooth LE moves TCP's framing in chunks that Kotlin carries over GATT
//! (ADR 0007).
//!
//! TCP stream framing, what each interface carries and UDP datagram checks
//! do no I/O (D27). The TCP and UDP drivers run on the caller's Tokio runtime
//! (D1, D28), and only `amid` uses them: no Tokio type reaches `ami-core`
//! (ADR 0003). LoRa radio limits do no I/O either (D53), so the RNode
//! driver and `ami-sim` share them.

mod bluetooth;
mod driver;
mod framing;
mod kind;
pub mod radio;
pub mod rnode;
mod tcp;
mod udp;

pub use ami_types::InterfaceId;
pub use bluetooth::{
    BluetoothConfig, BluetoothLink, BluetoothLinks, CHUNK_MAX, CHUNK_MIN, Chunker,
};
pub use driver::{Interface, InterfaceStats, QUEUE_LEN};
pub use framing::{FrameDecoder, Framing, encode_frame};
pub use kind::{IfaceError, InterfaceKind, datagram};
pub use tcp::{TcpAcceptor, TcpConfig, connect_tcp, listen_tcp};
pub use udp::open_udp;
