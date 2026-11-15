//! The driver task (decision register D33): packets from interfaces into the
//! engine, frames from the engine out to interfaces, and the engine's timers.
//! It owns the interfaces and never holds the engine's lock across a wait.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::Poll;
use std::time::Duration;

use ami_core::Ami;
use ami_iface::{Interface, InterfaceId};
use ami_node::{Engine, Millis};
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, sleep_until};

use crate::clock;
use crate::node::{Backend, Shared};

/// How soon to look again when frames wait for a full interface.
const RETRY: Duration = Duration::from_millis(5);

/// What one wait turned up.
#[derive(Debug, Default)]
struct Events {
    packets: Vec<(InterfaceId, Vec<u8>)>,
    closed: Vec<InterfaceId>,
    added: Vec<Interface>,
}

/// Stops the node when the driver ends for any reason, a panic included, so
/// sends are refused rather than queued with nothing to take them.
struct StopOnExit<'a>(&'a Ami<Backend>, &'a Shared);

impl Drop for StopOnExit<'_> {
    fn drop(&mut self) {
        self.1.stopped.store(true, Ordering::Release);
        self.0.close();
        self.1.interfaces.store(0, Ordering::Release);
    }
}

/// Runs until the node shuts down, then drops its interfaces.
pub(crate) async fn drive(
    network: Arc<Ami<Backend>>,
    shared: Arc<Shared>,
    mut adding: mpsc::Receiver<Interface>,
) {
    let _stop = StopOnExit(&network, &shared);
    let mut interfaces: Vec<Interface> = Vec::new();
    while !shared.stopped.load(Ordering::Acquire) {
        let wake_at = {
            let mut engine = network.backend().engine();
            let now = clock::now();
            if now >= engine.next_wake() {
                engine.tick(now);
            }
            flush(&mut engine, &interfaces, &shared, now);
            let mut at = Instant::from_std(clock::instant(engine.next_wake()));
            if engine.queued() > 0 {
                let now = Instant::now();
                at = at.min(now.checked_add(RETRY).unwrap_or(now));
            }
            at
        };
        let events = wait(&mut interfaces, &mut adding, &shared.wake, wake_at).await;
        apply(&network, &shared, &mut interfaces, events);
    }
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
        if !sent {
            shared.frames_dropped.fetch_add(1, Ordering::Relaxed);
        }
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
        let mut ready = notified.as_mut().poll(cx).is_ready() | timer.as_mut().poll(cx).is_ready();
        if let Poll::Ready(Some(interface)) = adding.poll_recv(cx) {
            events.added.push(interface);
            ready = true;
        }
        for interface in interfaces.iter_mut() {
            let id = interface.id();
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
fn apply(network: &Ami<Backend>, shared: &Shared, interfaces: &mut Vec<Interface>, events: Events) {
    let now = clock::now();
    let mut engine = network.backend().engine();
    for (id, packet) in &events.packets {
        engine.receive(*id, packet, now);
    }
    for id in &events.closed {
        engine.close_interface(*id);
    }
    interfaces.retain(|i| !events.closed.contains(&i.id()));
    for interface in events.added {
        let (id, kind) = (interface.id(), interface.kind());
        let fresh = !interfaces.iter().any(|i| i.id() == id);
        if fresh && engine.open_interface(id, kind.default_bitrate_bps(), kind.is_shared(), now) {
            interfaces.push(interface);
        } else {
            shared.interfaces_refused.fetch_add(1, Ordering::Relaxed);
        }
    }
    shared.interfaces.store(interfaces.len(), Ordering::Release);
}
