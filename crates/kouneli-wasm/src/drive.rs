//! The browser node's driver (ADR 0014): packets from its connection into
//! the engine, frames from the engine out to it, and the engine's timers.
//! It does what `kouneli-runner`'s driver does, for one connection, and
//! leaves the waiting to the page's event loop (`web`). The rules both
//! apply are the engine's (D112).
//!
//! The driver holds the engine's lock while it feeds the engine and hands
//! frames over, and a second lock on the same thread aborts WebAssembly.
//! So a connection, and whatever reads the streams, must never call back
//! into the node synchronously: they raise the signal, or queue work for
//! later (D139).

use kouneli_node::{Engine, Millis};
use kouneli_types::InterfaceId;

/// A WebSocket's bit rate, as `kouneli-iface` gives the gateway's side:
/// point to point, at IP speeds.
pub(crate) const BITRATE_BPS: u64 = 10_000_000;

/// One connection to a gateway, as the driver sees it.
pub(crate) trait Connection {
    /// Its interface in the engine.
    fn id(&self) -> InterfaceId;
    /// Whether it is open: the handshake is done and it hasn't closed.
    fn is_open(&self) -> bool;
    /// Whether it has closed, or failed to open.
    fn is_closed(&self) -> bool;
    /// Whether it takes another frame now without buffering past its bound.
    fn has_room(&self) -> bool;
    /// Hands `frame` over. False if it couldn't take it.
    fn send(&self, frame: &[u8]) -> bool;
    /// The packets that arrived since the last call, oldest first.
    fn take(&self) -> Vec<Vec<u8>>;
    /// Packets it dropped because it held as many as it keeps.
    fn overflowed(&self) -> u64;
    /// Closes it. Nothing more arrives.
    fn close(&self);
}

/// What the driver counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// Frames handed to the connection.
    pub(crate) sent: u64,
    /// Packets taken from it.
    pub(crate) received: u64,
    /// Frames it couldn't take.
    pub(crate) dropped: u64,
    /// Connections routing had no room for.
    pub(crate) refused: u64,
    /// Connections that closed before they opened.
    pub(crate) failed: u64,
}

/// Where the node's connection to a gateway stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectionState {
    /// None open, and none opening.
    None,
    /// One is opening, and none is open.
    Connecting,
    /// One is open. Another may be opening to replace it.
    Open,
}

/// The connection and what the driver counted.
#[derive(Default)]
pub(crate) struct Driver {
    connection: Option<Box<dyn Connection>>,
    pending: Option<Box<dyn Connection>>,
    counts: Counts,
    /// Packets dropped by connections already gone.
    overflowed_before: u64,
}

impl Driver {
    /// Takes `connection` in place of any open one, once it opens. The
    /// open one stays until then, and stays if the new one fails.
    pub(crate) fn connect(&mut self, connection: Box<dyn Connection>) {
        if let Some(waiting) = self.pending.replace(connection) {
            waiting.close();
        }
    }

    /// Whether a connection is open in the engine and to the gateway.
    pub(crate) fn is_connected(&self) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|c| c.is_open() && !c.is_closed())
    }

    pub(crate) fn state(&self) -> ConnectionState {
        if self.is_connected() {
            ConnectionState::Open
        } else if self.pending.as_ref().is_some_and(|c| !c.is_closed()) {
            ConnectionState::Connecting
        } else {
            ConnectionState::None
        }
    }

    pub(crate) const fn counts(&self) -> Counts {
        self.counts
    }

    /// Packets the connections dropped because the driver hadn't taken
    /// the ones before.
    pub(crate) fn overflowed(&self) -> u64 {
        let open = self.connection.as_ref().map_or(0, |c| c.overflowed());
        self.overflowed_before.saturating_add(open)
    }

    /// Feeds the engine what arrived, opens a new connection, runs the
    /// timers due at `now` and hands frames to the connection. Returns how
    /// long until the driver should look again, unless woken sooner.
    pub(crate) fn step(&mut self, engine: &mut Engine, now: Millis, unix: Option<u64>) -> Millis {
        if let Some(unix) = unix {
            engine.set_unix_time(now, unix);
        }
        self.hear(engine, now);
        self.open_pending(engine, now);
        if now >= engine.next_wake() {
            engine.tick(now);
        }
        self.flush(engine, now);
        let mut wait = engine.next_wake().0.saturating_sub(now.0);
        // Frames waiting for room aren't in `next_wake` (D40, D58).
        if let Some(within) = engine.look_again_within() {
            wait = wait.min(within.0);
        }
        Millis(wait)
    }

    /// Closes the connection and gives up on receipts still waiting, as
    /// nothing will settle them now (D61).
    pub(crate) fn stop(&mut self, engine: &mut Engine) {
        if let Some(waiting) = self.pending.take() {
            waiting.close();
        }
        if let Some(open) = self.connection.take() {
            self.forget(engine, open.as_ref());
            open.close();
        }
        engine.abandon_receipts();
    }

    fn hear(&mut self, engine: &mut Engine, now: Millis) {
        let Some(connection) = self.connection.as_ref() else {
            return;
        };
        let id = connection.id();
        let packets = connection.take();
        for packet in &packets {
            engine.receive(id, packet, now);
        }
        let heard = u64::try_from(packets.len()).unwrap_or(u64::MAX);
        self.counts.received = self.counts.received.saturating_add(heard);
        if connection.is_closed()
            && let Some(closed) = self.connection.take()
        {
            self.forget(engine, closed.as_ref());
        }
    }

    /// Once the new connection has opened, closes the old one and opens
    /// the new one's interface, which announces the node on it. One that
    /// closes first is dropped and counted; the old one stays.
    fn open_pending(&mut self, engine: &mut Engine, now: Millis) {
        let Some(waiting) = self.pending.as_ref() else {
            return;
        };
        if waiting.is_closed() {
            self.pending = None;
            self.counts.failed = self.counts.failed.saturating_add(1);
            return;
        }
        if !waiting.is_open() {
            return;
        }
        let Some(next) = self.pending.take() else {
            return;
        };
        if let Some(old) = self.connection.take() {
            self.forget(engine, old.as_ref());
            old.close();
        }
        if engine.open_interface(next.id(), BITRATE_BPS, false, now) {
            self.connection = Some(next);
        } else {
            self.counts.refused = self.counts.refused.saturating_add(1);
            next.close();
        }
    }

    fn flush(&mut self, engine: &mut Engine, now: Millis) {
        let Some(connection) = self.connection.as_ref() else {
            return;
        };
        let id = connection.id();
        let ready = |to: InterfaceId| to == id && connection.has_room();
        while let Some((_, frame)) = engine.next_frame_where(now, ready) {
            let count = if connection.send(&frame) {
                &mut self.counts.sent
            } else {
                &mut self.counts.dropped
            };
            *count = count.saturating_add(1);
        }
    }

    fn forget(&mut self, engine: &mut Engine, connection: &dyn Connection) {
        engine.close_interface(connection.id());
        self.overflowed_before = self
            .overflowed_before
            .saturating_add(connection.overflowed());
    }
}

#[cfg(test)]
mod tests;
