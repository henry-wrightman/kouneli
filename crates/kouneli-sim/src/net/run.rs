//! One step of a [`SimNet`]: node timers, frames out to links with room,
//! and deliveries in (decision register D37).

use core::time::Duration;

use kouneli_node::Millis;
use kouneli_types::InterfaceId;

use super::SimNet;
use super::lora::Shared;
use crate::SimInstant;

impl SimNet {
    /// The next delivery or node timer.
    pub(super) fn next_event(&self) -> Option<SimInstant> {
        let deliveries = self
            .wires
            .iter()
            .filter_map(|wire| wire.link.next_delivery_at());
        let timers = self.nodes.iter().filter_map(|node| {
            let wake = node.network.backend().engine().next_wake();
            SimInstant::from_start(Duration::ZERO).checked_add(Duration::from_millis(wake.0))
        });
        let airs = self
            .airs
            .iter()
            .filter_map(|shared| shared.air.next_event());
        deliveries
            .chain(airs)
            .chain(timers)
            .filter(|at| *at >= self.clock.now())
            .min()
    }

    /// Does everything due now: timers, frames out, deliveries in. True if
    /// anything moved.
    pub(super) fn step(&mut self) -> bool {
        let now = self.engine_now();
        // Frames that ended by now free their radios, heard or not.
        let at = self.clock.now();
        for shared in &mut self.airs {
            let _ = shared.air.advance(at);
        }
        for node in &self.nodes {
            let mut engine = node.network.backend().engine();
            if now >= engine.next_wake() {
                engine.tick(now);
            }
        }
        let sent = self.send_frames(now);
        let delivered = self.deliver(now);
        let heard = self.hear(now);
        sent || delivered || heard
    }

    fn send_frames(&mut self, now: Millis) -> bool {
        let at = self.clock.now();
        let mut moved = false;
        for node in &self.nodes {
            let mut engine = node.network.backend().engine();
            // Frames leave only for a link with room, as from kounelid's driver
            // (D33); the rest wait in the engine's class queues.
            loop {
                let mut ready: Vec<InterfaceId> = self
                    .wires
                    .iter()
                    .filter(|wire| wire.from == node.index && wire.link.in_flight() < wire.capacity)
                    .map(|wire| wire.from_interface)
                    .collect();
                ready.extend(self.airs.iter().flat_map(|shared| {
                    let tuned = shared.tuned.iter().filter(|t| t.node == node.index);
                    tuned
                        .filter(|t| shared.air.has_room(t.radio))
                        .map(|t| t.interface)
                }));
                let Some((interface, frame)) =
                    engine.next_frame_where(now, |interface| ready.contains(&interface))
                else {
                    break;
                };
                moved = true;
                let wire = self
                    .wires
                    .iter_mut()
                    .find(|wire| wire.from == node.index && wire.from_interface == interface);
                // The link had room and takes whole packets (`connect`
                // checked), so it takes the frame; its stats count anything
                // it refuses.
                if let Some(wire) = wire {
                    let _ = wire.link.send(at, frame);
                } else {
                    // A radio with room takes any packet; its stats count
                    // anything it refuses.
                    on_air(&mut self.airs, (node.index, interface), at, frame);
                }
            }
        }
        moved
    }

    /// Hands every frame a node's radio heard by now to that node, once
    /// each node has been told which of its own frames ended on the air.
    fn hear(&mut self, now: Millis) -> bool {
        let at = self.clock.now();
        let mut moved = self.report_sent(at);
        for shared in &mut self.airs {
            for tuned in &shared.tuned {
                while let Ok(Some(heard)) = shared.air.poll(tuned.radio, at) {
                    moved = true;
                    if let Some(node) = self.nodes.get(tuned.node) {
                        let mut engine = node.network.backend().engine();
                        engine.receive(tuned.interface, &heard.frame, now);
                    }
                }
            }
        }
        moved
    }

    /// Tells each node when each frame its radio put on the air ended there,
    /// as a radio's driver does (D93).
    fn report_sent(&mut self, at: SimInstant) -> bool {
        let mut moved = false;
        for shared in &mut self.airs {
            for tuned in &shared.tuned {
                while let Ok(Some((frame, ended))) = shared.air.poll_sent(tuned.radio, at) {
                    moved = true;
                    let ms = u64::try_from(ended.since_start().as_millis()).unwrap_or(u64::MAX);
                    if let Some(node) = self.nodes.get(tuned.node) {
                        let mut engine = node.network.backend().engine();
                        engine.frame_sent(tuned.interface, &frame, Millis(ms));
                    }
                }
            }
        }
        moved
    }

    fn deliver(&mut self, now: Millis) -> bool {
        let at = self.clock.now();
        let mut moved = false;
        for wire in &mut self.wires {
            while let Ok(Some(delivery)) = wire.link.poll(at) {
                moved = true;
                if !wire.reaches {
                    continue;
                }
                if let Some(node) = self.nodes.get(wire.to) {
                    let mut engine = node.network.backend().engine();
                    engine.receive(wire.to_interface, &delivery.frame, now);
                }
            }
        }
        moved
    }
}

/// Sends `frame` on the radio behind `node`'s `interface`, if it has one.
fn on_air(
    airs: &mut [Shared],
    (node, interface): (usize, InterfaceId),
    at: SimInstant,
    frame: Vec<u8>,
) {
    for shared in airs {
        let tuned = shared
            .tuned
            .iter()
            .find(|t| t.node == node && t.interface == interface);
        if let Some(radio) = tuned.map(|t| t.radio) {
            let _ = shared.air.send_packet(radio, at, frame);
            return;
        }
    }
}
