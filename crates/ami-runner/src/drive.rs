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

use crate::node::{Backend, Shared};
use crate::{clock, emission, radio};

/// How soon to look again when frames wait for a full interface.
const RETRY: Duration = Duration::from_millis(5);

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
struct StopOnExit<'a>(&'a Ami<Backend>, &'a Shared);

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
    network: Arc<Ami<Backend>>,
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
    network: &Ami<Backend>,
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
    if engine.emission_to_store().is_some() {
        // A write failed and frames wait: try again in a second (D58).
        let soon = Instant::now();
        return at.min(soon.checked_add(emission::RETRY_AFTER).unwrap_or(soon));
    }
    // A relay held for a full interface isn't in `next_wake` (D40).
    if engine.queued() == 0 && !engine.relays_held() {
        return at;
    }
    let soon = Instant::now();
    at.min(soon.checked_add(RETRY).unwrap_or(soon))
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
fn apply(network: &Ami<Backend>, shared: &Shared, interfaces: &mut Vec<Interface>, events: Events) {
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
        let (id, kind) = (interface.id(), interface.kind());
        let fresh = !interfaces.iter().any(|i| i.id() == id);
        if !fresh {
            // The ID belongs to the open interface, which stays live.
            shared.interfaces_refused.fetch_add(1, Ordering::Relaxed);
        } else if engine.open_interface(id, interface.bitrate_bps(), kind.is_shared(), now) {
            // Marked before the driver takes any frame: only the node's own
            // announces are queued by then (D65).
            if interface.encryption_allowed() || engine.set_encryption_allowed(id, false) {
                let air = interface.air();
                if let Some(timing) = air.and_then(|(lora, limit)| radio::air_timing(&lora, limit))
                {
                    let _ = engine.set_air_timing(id, timing);
                }
                interfaces.push(interface);
            } else {
                engine.close_interface(id);
                shared.forget(id);
                shared.interfaces_refused.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            shared.forget(id);
            shared.interfaces_refused.fetch_add(1, Ordering::Relaxed);
        }
    }
    shared.interfaces.store(interfaces.len(), Ordering::Release);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use ami_core::{Ami, Aspect, InboundConfig, Inboxes};
    use ami_iface::{
        Interface, InterfaceId, QUEUE_LEN, TcpConfig, connect_tcp, listen_tcp, open_udp,
    };
    use ami_node::{ANNOUNCE_INTERVAL, Engine, IdentityKeys, Millis, NodeBackend, RouterConfig};
    use tokio::time::Instant;

    use super::{RETRY, flush, prepare};
    use crate::clock;
    use crate::node::{Backend, Shared};

    fn network() -> Ami<Backend> {
        let inboxes = Inboxes::new(InboundConfig::default());
        let keys = IdentityKeys::generate().unwrap();
        let engine = Engine::new(keys, RouterConfig::default(), inboxes.clone()).unwrap();
        let now: fn() -> Millis = clock::now;
        Ami::new(NodeBackend::new(engine, now), inboxes)
    }

    fn run<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn open(network: &Ami<Backend>, id: InterfaceId, now: Millis) {
        assert!(
            network
                .backend()
                .engine()
                .open_interface(id, 10_000_000, false, now)
        );
    }

    fn register(network: &Ami<Backend>, now: Millis) {
        network
            .backend()
            .engine()
            .register(&Aspect::new("kizuna.zone").unwrap(), now);
    }

    #[test]
    fn frames_held_for_an_unstored_time_wake_the_driver_a_second_later() {
        let (network, shared) = (network(), Shared::default());
        open(&network, InterfaceId::new(1), Millis(0));
        network.backend().engine().keep_emission_times(0);
        register(&network, Millis(0));
        let before = Instant::now();
        let at = prepare(&network, &[], &shared, Millis(0));
        assert!(at >= before + Duration::from_millis(900));
        assert!(at <= Instant::now() + Duration::from_secs(1));
    }

    #[test]
    fn with_nothing_queued_the_driver_waits_for_the_next_timer() {
        let (network, shared) = (network(), Shared::default());
        let at = prepare(&network, &[], &shared, Millis(0));
        assert!(at > Instant::now() + Duration::from_secs(3_600));
    }

    #[test]
    fn frames_waiting_for_an_interface_bring_the_next_look_close() {
        let (network, shared) = (network(), Shared::default());
        let now = clock::now();
        open(&network, InterfaceId::new(1), now);
        register(&network, now);
        let at = prepare(&network, &[], &shared, now);
        assert!(at <= Instant::now() + RETRY);
        assert_eq!(network.backend().engine().queued(), 1, "the frame waits");
        assert_eq!(shared.frames_dropped.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_relay_held_for_a_full_interface_brings_the_next_look_close() {
        run(async {
            let inboxes = Inboxes::new(InboundConfig::default());
            let keys = IdentityKeys::generate().unwrap();
            let config = RouterConfig {
                transport: Some(*keys.public().hash().as_bytes()),
                ..RouterConfig::default()
            };
            let engine = Engine::new(keys, config, inboxes.clone()).unwrap();
            let now: fn() -> Millis = clock::now;
            let relay = Ami::new(NodeBackend::new(engine, now), inboxes);
            let shared = Shared::default();
            let any: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
            let full = open_udp(InterfaceId::new(1), any, any).await.unwrap();
            for _ in 0..QUEUE_LEN {
                full.send(vec![0; 20]).unwrap();
            }
            open(&relay, full.id(), Millis(0));
            open(&relay, InterfaceId::new(2), Millis(0));
            // Another node's announce arrives on the second interface.
            let peer = network();
            open(&peer, InterfaceId::new(1), Millis(0));
            register(&peer, Millis(0));
            let (_, announce) = peer.backend().engine().next_frame(Millis(0)).unwrap();
            // A minute on, the relay budget covers the announce at once.
            let now = Millis(60_000);
            relay
                .backend()
                .engine()
                .receive(InterfaceId::new(2), &announce, now);
            let at = prepare(&relay, &[full], &shared, now);
            assert!(relay.backend().engine().relays_held());
            assert!(at <= Instant::now() + RETRY);
        });
    }

    #[test]
    fn due_timers_run_and_others_wait() {
        let (network, shared) = (network(), Shared::default());
        open(&network, InterfaceId::new(1), Millis(0));
        register(&network, Millis(0));
        while network.backend().engine().next_frame(Millis(0)).is_some() {}
        prepare(&network, &[], &shared, Millis(1));
        assert_eq!(network.backend().engine().queued(), 0);
        prepare(&network, &[], &shared, ANNOUNCE_INTERVAL);
        assert_eq!(network.backend().engine().queued(), 1, "announced again");
    }

    #[test]
    fn frames_for_a_full_interface_wait_while_others_go() {
        run(async {
            let (network, shared) = (network(), Shared::default());
            let any: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
            let full = open_udp(InterfaceId::new(1), any, any).await.unwrap();
            let free = open_udp(InterfaceId::new(2), any, any).await.unwrap();
            // The writer can't run until this task yields, so the queue stays full.
            for _ in 0..QUEUE_LEN {
                full.send(vec![0; 20]).unwrap();
            }
            let now = clock::now();
            open(&network, full.id(), now);
            open(&network, free.id(), now);
            register(&network, now);
            let mut engine = network.backend().engine();
            flush(&mut engine, &[full, free], &shared, now);
            assert_eq!(engine.queued(), 1, "the full interface's announce waits");
            assert_eq!(shared.frames_dropped.load(Ordering::Relaxed), 0);
            assert_eq!(
                shared.frames_sent.load(Ordering::Relaxed),
                1,
                "the free one's"
            );
        });
    }

    #[test]
    fn a_frame_for_an_interface_that_closed_is_counted_as_dropped() {
        run(async {
            let (network, shared) = (network(), Shared::default());
            let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
                .await
                .unwrap();
            let addr = acceptor.local_addr().unwrap();
            let accepting = tokio::spawn(async move { acceptor.accept(InterfaceId::new(9)).await });
            let ours: Interface = connect_tcp(InterfaceId::new(1), addr, TcpConfig::default())
                .await
                .unwrap();
            drop(accepting.await.unwrap().unwrap());
            for _ in 0..500 {
                if ours.is_closed() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let now = clock::now();
            open(&network, ours.id(), now);
            register(&network, now);
            flush(&mut network.backend().engine(), &[ours], &shared, now);
            assert_eq!(shared.frames_dropped.load(Ordering::Relaxed), 1);
            assert_eq!(shared.frames_sent.load(Ordering::Relaxed), 0);
        });
    }
}
