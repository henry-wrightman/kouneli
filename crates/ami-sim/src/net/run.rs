//! One step of a [`SimNet`]: node timers, frames out to links with room,
//! and deliveries in (decision register D37).

use core::time::Duration;

use ami_node::Millis;
use ami_types::InterfaceId;

use super::SimNet;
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
        deliveries
            .chain(timers)
            .filter(|at| *at >= self.clock.now())
            .min()
    }

    /// Does everything due now: timers, frames out, deliveries in. True if
    /// anything moved.
    pub(super) fn step(&mut self) -> bool {
        let now = self.engine_now();
        for node in &self.nodes {
            let mut engine = node.network.backend().engine();
            if now >= engine.next_wake() {
                engine.tick(now);
            }
        }
        let sent = self.send_frames(now);
        let delivered = self.deliver(now);
        sent || delivered
    }

    fn send_frames(&mut self, now: Millis) -> bool {
        let at = self.clock.now();
        let mut moved = false;
        for node in &self.nodes {
            let mut engine = node.network.backend().engine();
            // Frames leave only for a link with room, as from amid's driver
            // (D33); the rest wait in the engine's class queues.
            loop {
                let ready: Vec<InterfaceId> = self
                    .wires
                    .iter()
                    .filter(|wire| wire.from == node.index && wire.link.in_flight() < wire.capacity)
                    .map(|wire| wire.from_interface)
                    .collect();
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
