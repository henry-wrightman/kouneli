//! Interface drivers: TCP, UDP, RNode serial or Bluetooth, KISS TNCs (spec §7,
//! decision register D27).
//!
//! Bluetooth LE moves TCP's framing in chunks that Kotlin carries over GATT
//! (ADR 0007).
//!
//! A driver outside this crate builds its interface with
//! [`Interface::driven`], as `kouneli-ws`'s WebSocket connections do
//! (ADR 0014).
//!
//! TCP stream framing, what each interface carries and UDP datagram checks
//! do no I/O (D27). The TCP and UDP drivers run on the caller's Tokio runtime
//! (D1, D28), and only `kounelid` uses them: no Tokio type reaches `kouneli-core`
//! (ADR 0003). The radio rules, in `kouneli-radio` and re-exported here as
//! [`radio`], do no I/O either (D53, D109), so radio drivers and
//! `kouneli-sim` share them (ADR 0015).

mod access;
mod bluetooth;
mod driver;
mod framing;
mod kind;
pub mod kiss;
mod on_air;
pub mod rnode;
#[cfg(all(feature = "serial", unix))]
pub mod serial;
mod tcp;
mod timed_read;
mod udp;

pub use access::{ACCESS_CODE_LEN_IP, Access};
pub use bluetooth::{
    BluetoothConfig, BluetoothLink, BluetoothLinks, CHUNK_MAX, CHUNK_MIN, Chunker,
};
pub use driver::{Interface, InterfaceStats, QUEUE_LEN, Uplink};
pub use framing::{FrameDecoder, Framing, encode_frame};
pub use kind::{IfaceError, InterfaceKind, datagram};
pub use kouneli_radio as radio;
pub use kouneli_types::InterfaceId;
pub use on_air::Drivers;
pub use tcp::{
    FAILED_CODES_BURST, PEERS_MAX, PeerList, PeerListError, TcpAcceptor, TcpConfig, connect_tcp,
    listen_tcp,
};
pub use udp::{open_udp, open_udp_with};
