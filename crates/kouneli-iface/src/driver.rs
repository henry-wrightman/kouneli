//! What a driver hands its user (decision register D28): an interface with
//! bounded queues each way, counters, and the tasks behind it.
//!
//! Queues drop rather than block: a full inbound queue drops the newest
//! packet, a full outbound queue refuses it, and both are counted.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use kouneli_wire::{ACCESS_FLAG, AccessError};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::radio::{AirtimeLimit, LoraParams};
use crate::{Access, IfaceError, InterfaceKind};

/// Packets each queue holds (*provisional*).
pub const QUEUE_LEN: usize = 64;

/// One interface: a TCP connection, a UDP socket, an RNode, a KISS TNC, a
/// Bluetooth connection, or a browser's WebSocket connection.
#[derive(Debug)]
pub struct Interface {
    id: InterfaceId,
    kind: InterfaceKind,
    incoming: mpsc::Receiver<Vec<u8>>,
    outgoing: mpsc::Sender<Vec<u8>>,
    counters: Arc<Counters>,
    local: Option<std::net::SocketAddr>,
    tasks: Vec<AbortHandle>,
    /// Whether it may carry encrypted traffic (spec §7, CRYPTO-1).
    encryption: bool,
    /// The bitrate the node's announce budget should assume.
    bitrate_bps: u64,
    /// Packets reported as gone on the air, with when each ended.
    sent: mpsc::Receiver<(Vec<u8>, Instant)>,
    /// A radio's LoRa settings and airtime limit, for its timing (D90),
    /// boxed so an interface handed back in an error stays small.
    air: Option<Box<(LoraParams, Option<AirtimeLimit>)>>,
    /// The access code what it sends is sealed with (D132).
    access: Option<Access>,
}

/// What an interface has dropped so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InterfaceStats {
    /// Packets received but not handed up: while the inbound queue was
    /// full, or while a KISS TNC is held (D104).
    pub dropped_incoming: u64,
    /// Packets refused because the outbound queue was full.
    pub refused_outgoing: u64,
    /// Frames or datagrams dropped as malformed, oversized or too short.
    pub bad_frames: u64,
    /// Packets a radio refused to send: over its airtime limit, encrypted on
    /// an amateur channel, that it couldn't read or encode, or while a KISS
    /// TNC is held (D64, D66, D104).
    pub refused_radio: u64,
    /// Frames dropped for their access code: one that doesn't check, none
    /// on an interface that needs one, or one on an interface without
    /// (spec §13, D132). A frame too long for the interface counts as a bad
    /// frame instead, whatever it carries.
    pub refused_access: u64,
}

/// Counters the driver's tasks share with the interface.
#[derive(Debug, Default)]
struct Counters {
    dropped_incoming: AtomicU64,
    refused_outgoing: AtomicU64,
    bad_frames: AtomicU64,
    refused_radio: AtomicU64,
    refused_access: AtomicU64,
}

/// The reader's end of an interface: where received packets go, and the
/// counters.
#[derive(Debug)]
pub struct Uplink {
    incoming: mpsc::Sender<Vec<u8>>,
    counters: Arc<Counters>,
    /// Packets that went on the air, and when each ended.
    sent: mpsc::Sender<(Vec<u8>, Instant)>,
    /// The access code what it receives must carry (D132).
    access: Option<Access>,
}

impl Uplink {
    /// Counts frames or datagrams dropped as malformed.
    pub fn bad_frames(&self, count: u64) {
        self.counters.bad_frames.fetch_add(count, Ordering::Relaxed);
    }

    /// Counts received packets dropped rather than handed up, such as while
    /// a radio is held (D104).
    pub(crate) fn dropped_incoming(&self, count: u64) {
        self.counters
            .dropped_incoming
            .fetch_add(count, Ordering::Relaxed);
    }

    /// Counts a packet a radio's limits refused.
    pub(crate) fn refused_radio(&self) {
        self.counters.refused_radio.fetch_add(1, Ordering::Relaxed);
    }

    /// Reports `packet` as on the air until `ended`. With the report queue
    /// full, it is dropped: the node then treats the packet as never sent.
    pub(crate) fn sent(&self, packet: Vec<u8>, ended: Instant) {
        let _ = self.sent.try_send((packet, ended));
    }

    /// The packet in a received `frame` once its access code checks, or
    /// `None`, counted, for one dropped for its code (spec §13). Without a
    /// code, a frame with the flag is dropped and any other passes as it is.
    pub(crate) fn open(&self, frame: Vec<u8>) -> Option<Vec<u8>> {
        let opened = match &self.access {
            Some(access) => access.code().open(&frame).ok(),
            None => frame
                .first()
                .is_none_or(|byte| byte & ACCESS_FLAG == 0)
                .then_some(frame),
        };
        if opened.is_none() {
            self.refused_access();
        }
        opened
    }

    /// Counts a frame dropped for its access code.
    pub(crate) fn refused_access(&self) {
        self.counters.refused_access.fetch_add(1, Ordering::Relaxed);
    }

    /// Hands a received frame up once its access code checks, or drops it,
    /// counted, while the inbound queue is full. Returns false once the
    /// interface is gone.
    pub fn deliver(&self, frame: Vec<u8>) -> bool {
        self.open(frame).is_none_or(|packet| self.hand_up(packet))
    }

    /// Hands a packet up, or drops it, counted, while the inbound queue is
    /// full. Returns false once the interface is gone.
    pub(crate) fn hand_up(&self, packet: Vec<u8>) -> bool {
        match self.incoming.try_send(packet) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.counters
                    .dropped_incoming
                    .fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }
}

impl Interface {
    /// A new interface, the reader's end, and the queue the writer drains.
    pub(crate) fn new(
        id: InterfaceId,
        kind: InterfaceKind,
        local: Option<std::net::SocketAddr>,
    ) -> (Self, Uplink, mpsc::Receiver<Vec<u8>>) {
        Self::with_access(id, kind, local, None)
    }

    /// As [`Interface::new`], sealing what it sends and opening what it
    /// receives with `access`, if given (D132). Not for radios, whose
    /// drivers report what they sent as it was queued.
    pub(crate) fn with_access(
        id: InterfaceId,
        kind: InterfaceKind,
        local: Option<std::net::SocketAddr>,
        access: Option<Access>,
    ) -> (Self, Uplink, mpsc::Receiver<Vec<u8>>) {
        let (incoming_tx, incoming) = mpsc::channel(QUEUE_LEN);
        let (outgoing, outgoing_rx) = mpsc::channel(QUEUE_LEN);
        let counters = Arc::new(Counters::default());
        let (sent_tx, sent) = mpsc::channel(QUEUE_LEN);
        let interface = Self {
            id,
            kind,
            incoming,
            outgoing,
            counters: Arc::clone(&counters),
            local,
            tasks: Vec::new(),
            encryption: true,
            bitrate_bps: kind.default_bitrate_bps(),
            air: None,
            sent,
            access: access.clone(),
        };
        let uplink = Uplink {
            incoming: incoming_tx,
            counters,
            sent: sent_tx,
            access,
        };
        (interface, uplink, outgoing_rx)
    }

    /// An interface whose driver is outside this crate, as `kouneli-ws`'s
    /// WebSocket connections are (ADR 0014): the interface, the driver's end
    /// for what it receives, and the queue of packets to send, which the
    /// driver drains. The driver hands its tasks to [`Interface::hold`].
    ///
    /// Not for radios: an interface built this way may carry encryption and
    /// has no airtime settings, which only this crate's radio drivers set
    /// (CRYPTO-1, D90).
    #[must_use]
    pub fn driven(id: InterfaceId, kind: InterfaceKind) -> (Self, Uplink, mpsc::Receiver<Vec<u8>>) {
        Self::new(id, kind, None)
    }

    /// Keeps the driver's tasks, so dropping the interface stops them.
    pub fn hold(&mut self, tasks: impl IntoIterator<Item = AbortHandle>) {
        self.tasks.extend(tasks);
    }

    /// Marks the interface as one that may carry nothing encrypted.
    pub(crate) const fn refuse_encryption(&mut self) {
        self.encryption = false;
    }

    /// Sets the bitrate the node's announce budget should assume.
    pub(crate) const fn set_bitrate_bps(&mut self, bitrate_bps: u64) {
        self.bitrate_bps = bitrate_bps;
    }

    /// Records a radio's LoRa settings and its region's airtime limit.
    pub(crate) fn set_air(&mut self, lora: LoraParams, limit: Option<AirtimeLimit>) {
        self.air = Some(Box::new((lora, limit)));
    }

    /// A LoRa radio's settings and its region's airtime limit, if any, from
    /// which the node's driver works out the interface's timing (D90).
    /// `None` for anything but a LoRa radio.
    #[must_use]
    pub fn air(&self) -> Option<(LoraParams, Option<AirtimeLimit>)> {
        self.air.as_deref().copied()
    }

    /// The bitrate the node's announce budget should assume (D21): the
    /// kind's default, or a radio's from its settings.
    #[must_use]
    pub const fn bitrate_bps(&self) -> u64 {
        self.bitrate_bps
    }

    /// Whether the interface may carry encrypted traffic: false on a radio
    /// channel configured for amateur use (spec §7, CRYPTO-1). The node
    /// should be told, so it sends nothing encrypted there (D65).
    #[must_use]
    pub const fn encryption_allowed(&self) -> bool {
        self.encryption
    }

    /// The interface's ID, chosen by whoever opened it.
    #[must_use]
    pub const fn id(&self) -> InterfaceId {
        self.id
    }

    /// The interface's kind.
    #[must_use]
    pub const fn kind(&self) -> InterfaceKind {
        self.kind
    }

    /// The local address of a UDP socket.
    #[must_use]
    pub const fn local_addr(&self) -> Option<std::net::SocketAddr> {
        self.local
    }

    /// Queues `packet` to send, without waiting, sealed with the interface's
    /// access code if it has one.
    ///
    /// # Errors
    ///
    /// [`IfaceError::TooLarge`] over the MTU, [`IfaceError::QueueFull`] when
    /// the outbound queue is full, or [`IfaceError::Closed`]. With an access
    /// code, [`IfaceError::TooShort`] for a packet no code can seal, and
    /// [`IfaceError::Flagged`] for one that already has the flag.
    pub fn send(&self, packet: Vec<u8>) -> Result<(), IfaceError> {
        if packet.len() > MTU {
            return Err(IfaceError::TooLarge);
        }
        let packet = match &self.access {
            Some(access) => access.code().seal(&packet).map_err(|error| match error {
                AccessError::Flagged => IfaceError::Flagged,
                // Past the MTU check, only a packet too short is left.
                _ => IfaceError::TooShort,
            })?,
            None => packet,
        };
        self.outgoing.try_send(packet).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                self.counters
                    .refused_outgoing
                    .fetch_add(1, Ordering::Relaxed);
                IfaceError::QueueFull
            }
            mpsc::error::TrySendError::Closed(_) => IfaceError::Closed,
        })
    }

    /// The next packet the driver reports as having gone on the air, and
    /// when it ended there: a radio's driver reports each one, so the node
    /// can time what follows from it (D93). Other drivers report none.
    pub fn try_sent(&mut self) -> Option<(Vec<u8>, Instant)> {
        self.sent.try_recv().ok()
    }

    /// As [`Interface::try_sent`], waiting for the next report: `None` once
    /// the driver can send no more, which a driver that never reports, or
    /// one that has stopped, never does.
    pub async fn sent(&mut self) -> Option<(Vec<u8>, Instant)> {
        self.sent.recv().await
    }

    /// The next packet received, without waiting.
    pub fn try_recv(&mut self) -> Option<Vec<u8>> {
        self.incoming.try_recv().ok()
    }

    /// The next packet received, or `None` once the interface has closed
    /// and every packet queued has been taken.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.incoming.recv().await
    }

    /// Whether [`Interface::send`] would queue a packet now rather than
    /// refuse it as full.
    #[must_use]
    pub fn has_room(&self) -> bool {
        self.outgoing.capacity() > 0
    }

    /// Whether the driver has stopped. Its reader stops last, whichever
    /// direction ended first, so that is what this checks.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.incoming.is_closed()
    }

    /// What the interface has dropped so far.
    #[must_use]
    pub fn stats(&self) -> InterfaceStats {
        InterfaceStats {
            dropped_incoming: self.counters.dropped_incoming.load(Ordering::Relaxed),
            refused_outgoing: self.counters.refused_outgoing.load(Ordering::Relaxed),
            bad_frames: self.counters.bad_frames.load(Ordering::Relaxed),
            refused_radio: self.counters.refused_radio.load(Ordering::Relaxed),
            refused_access: self.counters.refused_access.load(Ordering::Relaxed),
        }
    }
}

impl Drop for Interface {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests;
