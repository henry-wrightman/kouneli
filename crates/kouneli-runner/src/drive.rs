//! The driver task (decision register D33): packets from interfaces into the
//! engine, frames from the engine out to interfaces, and the engine's timers.
//! It owns the interfaces and never holds the engine's lock across a wait.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::Poll;
use std::time::Duration;

use kouneli_core::Kouneli;
use kouneli_iface::{Interface, InterfaceId, InterfaceKind};
use kouneli_node::{Engine, Millis};
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, sleep_until};

use crate::node::{Backend, Shared};
use crate::{clock, emission, radio};

/// What one wait turned up.
#[derive(Debug, Default)]
struct Events {
    packets: Vec<(InterfaceId, Vec<u8>)>,
    /// Packets on the air and when each ended, which wake the driver (D93).
    sent: Vec<(InterfaceId, Vec<u8>, std::time::Instant)>,
    closed: Vec<InterfaceId>,
    added: Vec<Interface>,
    /// The node was dropped without shutting down.
    dropped: bool,
}

/// Stops the node when the driver ends for any reason: shutdown, the node
/// being dropped, or a panic. Sends are then refused rather than queued with
/// nothing to take them, and receipts still waiting are unconfirmed (D61).
struct StopOnExit<'a>(&'a Kouneli<Backend>, &'a Shared);

impl Drop for StopOnExit<'_> {
    fn drop(&mut self) {
        self.0.close();
        self.0.backend().engine().abandon_receipts();
        self.1.stop();
        self.1.interfaces.store(0, Ordering::Release);
    }
}

/// Runs until the node shuts down, then drops its interfaces.
pub(crate) async fn drive(
    network: Arc<Kouneli<Backend>>,
    shared: Arc<Shared>,
    mut adding: mpsc::Receiver<Interface>,
) {
    let _stop = StopOnExit(&network, &shared);
    let mut interfaces: Vec<Interface> = Vec::new();
    while !shared.is_stopped() {
        let wake_at = prepare(&network, &interfaces, &shared, clock::now());
        let events = wait(&mut interfaces, &mut adding, &shared.wake, wake_at).await;
        if events.dropped {
            break;
        }
        apply(&network, &shared, &mut interfaces, events);
    }
}

/// Runs the engine's timers if they are due at `now`, hands its frames to
/// interfaces with room, and says when to look again: at the next timer, or
/// soon if frames wait for a full interface.
fn prepare(
    network: &Kouneli<Backend>,
    interfaces: &[Interface],
    shared: &Shared,
    now: Millis,
) -> Instant {
    let mut engine = network.backend().engine();
    if let Some(unix) = clock::unix_now() {
        engine.set_unix_time(now, unix);
    }
    if now >= engine.next_wake() {
        engine.tick(now);
    }
    // Before any frame leaves: they wait for a new emission time (D58).
    emission::store_due(&shared.emission, &mut engine);
    flush(&mut engine, interfaces, shared, now);
    let at = Instant::from_std(clock::instant(engine.next_wake()));
    // Frames waiting aren't in `next_wake` (D40, D58).
    let Some(within) = engine.look_again_within() else {
        return at;
    };
    let soon = Instant::now();
    at.min(
        soon.checked_add(Duration::from_millis(within.0))
            .unwrap_or(soon),
    )
}

/// Hands the engine's frames to interfaces with room. Frames for a full
/// interface wait in the engine, within its share of the queues.
fn flush(engine: &mut Engine, interfaces: &[Interface], shared: &Shared, now: Millis) {
    let ready = |id: InterfaceId| interfaces.iter().any(|i| i.id() == id && i.has_room());
    while let Some((id, frame)) = engine.next_frame_where(now, ready) {
        // Room was checked, and only this task sends, so this fails only if
        // the interface closed meanwhile; its close follows.
        let sent = interfaces
            .iter()
            .find(|i| i.id() == id)
            .is_some_and(|interface| interface.send(frame).is_ok());
        let count = if sent {
            &shared.frames_sent
        } else {
            &shared.frames_dropped
        };
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// Waits for a packet, a closed interface, a new interface, a send, or the
/// next timer. Takes at most one packet from each interface, so none can
/// starve the others.
async fn wait(
    interfaces: &mut [Interface],
    adding: &mut mpsc::Receiver<Interface>,
    wake: &Notify,
    wake_at: Instant,
) -> Events {
    let mut events = Events::default();
    let mut notified = pin!(wake.notified());
    let mut timer = pin!(sleep_until(wake_at));
    poll_fn(|cx| {
        let mut ready = false;
        if notified.as_mut().poll(cx).is_ready() {
            ready = true;
        }
        if timer.as_mut().poll(cx).is_ready() {
            ready = true;
        }
        match adding.poll_recv(cx) {
            Poll::Ready(Some(interface)) => events.added.push(interface),
            Poll::Ready(None) => events.dropped = true,
            Poll::Pending => {}
        }
        ready |= !events.added.is_empty() || events.dropped;
        for interface in interfaces.iter_mut() {
            let id = interface.id();
            if let Poll::Ready(Some((packet, ended))) = pin!(interface.sent()).poll(cx) {
                events.sent.push((id, packet, ended));
                ready = true;
            }
            match pin!(interface.recv()).poll(cx) {
                Poll::Ready(Some(packet)) => events.packets.push((id, packet)),
                Poll::Ready(None) => events.closed.push(id),
                Poll::Pending => continue,
            }
            ready = true;
        }
        if ready {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    events
}

/// Feeds what the wait turned up to the engine.
fn apply(
    network: &Kouneli<Backend>,
    shared: &Shared,
    interfaces: &mut Vec<Interface>,
    events: Events,
) {
    let now = clock::now();
    let mut engine = network.backend().engine();
    // A packet's proofs may be among what arrived: its report goes first.
    radio::report_sent(&mut engine, &events.sent);
    for (id, packet) in &events.packets {
        engine.receive(*id, packet, now);
    }
    let received = u64::try_from(events.packets.len()).unwrap_or(u64::MAX);
    shared
        .frames_received
        .fetch_add(received, Ordering::Relaxed);
    for id in &events.closed {
        engine.close_interface(*id);
        shared.forget(*id);
    }
    interfaces.retain(|i| !events.closed.contains(&i.id()));
    for interface in events.added {
        open(&mut engine, shared, interfaces, interface, now);
    }
    shared.interfaces.store(interfaces.len(), Ordering::Release);
}

/// Opens an added interface in the engine, marked before the driver takes
/// any frame: only the node's own announces are queued by then (D65). A
/// browser's connection shares the gateway's budgets (D117), and a radio
/// takes no browser's announces (D135). Refused and counted if its ID is in
/// use, routing has no room, or it can't be marked.
fn open(
    engine: &mut Engine,
    shared: &Shared,
    interfaces: &mut Vec<Interface>,
    interface: Interface,
    now: Millis,
) {
    let (id, kind) = (interface.id(), interface.kind());
    if interfaces.iter().any(|i| i.id() == id) {
        // The ID belongs to the open interface, which stays live.
        shared.interfaces_refused.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if !engine.open_interface(id, interface.bitrate_bps(), kind.is_shared(), now) {
        shared.forget(id);
        shared.interfaces_refused.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let gateway = kind != InterfaceKind::WebSocket || engine.mark_gateway(id, now);
    let radio = !kind.is_radio() || engine.mark_radio(id);
    let plain = interface.encryption_allowed() || engine.set_encryption_allowed(id, false);
    if !gateway || !radio || !plain {
        engine.close_interface(id);
        shared.forget(id);
        shared.interfaces_refused.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let air = interface.air();
    if let Some(timing) = air.and_then(|(lora, limit)| radio::air_timing(&lora, limit)) {
        let _ = engine.set_air_timing(id, timing);
    }
    interfaces.push(interface);
}

#[cfg(test)]
mod tests;
