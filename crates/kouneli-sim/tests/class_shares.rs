//! Priority classes under sustained load in the simulator (spec §11,
//! decision register D9, D70): while every class has more waiting than a
//! slow link carries, the classes other than `control` share it by weight,
//! and `control` still goes first.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Destination, Inbound, InboundConfig, Network, Priority, SendError};
use kouneli_sim::{LinkConfig, SimNet, SimNode};

/// The weighted classes, highest first, and their weights (D70).
const WEIGHTED: [(Priority, usize); 4] = [
    (Priority::Consensus, 8),
    (Priority::Payment, 4),
    (Priority::Sync, 2),
    (Priority::Bulk, 1),
];
/// One frame in flight at a time, each taking this long to arrive: 50
/// frames a second, half the receiver's inbound budget (D30), so the link,
/// not the receiver, is what the classes share.
const FRAME_TIME: Duration = Duration::from_millis(20);
/// How often the sender tops its queues up and the receiver reads.
const STEP: Duration = Duration::from_millis(100);
/// Every payload is the same length, so each class's share of bytes is
/// close to its share of frames.
const PAYLOAD: [u8; 100] = [7; 100];
/// Most frames of these payloads in one weight's worth of a round (D70: an
/// MTU of bytes), single packet or link message.
const ROUND_FRAMES: usize = 3;
/// 30 simulated seconds: about 1,500 frames across the link.
const LOAD_STEPS: u32 = 300;

fn aspect() -> Aspect {
    Aspect::new("sim.load").unwrap()
}

/// Polls a future that is ready at once, as the node's sends are.
fn now<F: core::future::Future>(future: F) -> F::Output {
    let mut future = core::pin::pin!(future);
    let mut context = core::task::Context::from_waker(core::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        core::task::Poll::Ready(output) => output,
        core::task::Poll::Pending => panic!("a send should be ready at once"),
    }
}

/// A sender and a receiver joined by a link that carries one frame at a
/// time.
struct Bottleneck {
    net: SimNet,
    a: SimNode,
    b: SimNode,
    to_b: Destination,
    at_b: Inbound,
}

impl Bottleneck {
    /// With the receiver's announce already at the sender, which opens
    /// links to it if `links`.
    fn new(seed: u64, links: bool) -> Self {
        let mut net = SimNet::new(seed);
        let a = net.add_node(InboundConfig::default()).unwrap();
        let b = net.add_node(InboundConfig::default()).unwrap();
        let config = LinkConfig {
            base_delay: FRAME_TIME,
            ..LinkConfig::new(1, 500)
        };
        net.connect(&a, &b, config).unwrap();
        a.network().backend().engine().set_open_links(links);
        let at_b = b.network().subscribe(&aspect());
        let to_b = b.register(&aspect());
        assert!(net.settle(), "the announces cross before the load starts");
        Self {
            net,
            a,
            b,
            to_b,
            at_b,
        }
    }

    /// Sends until every weighted class's queue is full.
    fn top_up(&self) {
        for (class, _) in WEIGHTED {
            loop {
                let payload = Bytes::from_static(&PAYLOAD);
                match now(self.a.network().send(&self.to_b, class, payload)) {
                    Ok(_) => {}
                    Err(SendError::QueueFull { .. }) => break,
                    Err(error) => panic!("{class:?}: {error}"),
                }
            }
        }
    }

    /// Adds the messages the receiver has to `counts`, by class, highest
    /// first.
    fn drain(&self, counts: &mut [usize; 4]) {
        while let Some(message) = self.at_b.try_recv() {
            let slot = WEIGHTED
                .iter()
                .position(|(class, _)| *class == message.class);
            let count = &mut counts[slot.unwrap()];
            *count = count.saturating_add(1);
        }
    }

    /// Runs `steps` steps of sustained load, returning what arrived per
    /// class.
    fn load(&mut self, steps: u32) -> [usize; 4] {
        let mut counts = [0; 4];
        for _ in 0..steps {
            self.top_up();
            self.net.run_for(STEP);
            self.drain(&mut counts);
        }
        counts
    }
}

/// Every class got at least its weighted share of what arrived, less two
/// rounds of slack.
fn assert_shares(counts: [usize; 4]) {
    let total: usize = counts.iter().sum();
    assert!(total > 1_200, "the link stayed busy: {counts:?}");
    let weights: usize = WEIGHTED.iter().map(|(_, weight)| weight).sum();
    for ((class, weight), got) in WEIGHTED.iter().zip(counts) {
        let share = total.saturating_mul(*weight).checked_div(weights).unwrap();
        assert!(
            got.saturating_add(weight.saturating_mul(2 * ROUND_FRAMES)) >= share,
            "{class:?} got {got} of {total}, its share {share}: {counts:?}"
        );
    }
}

#[test]
fn prio_2_every_class_moves_under_sustained_load() {
    let mut sim = Bottleneck::new(41, false);
    assert_shares(sim.load(LOAD_STEPS));
}

#[test]
fn prio_2_the_shares_hold_over_links() {
    let mut sim = Bottleneck::new(42, true);
    let counts = sim.load(LOAD_STEPS);
    let peer = sim.b.network().local_identity();
    // The link takes what its window allows; the rest go as single
    // packets (D42), all through the same class queues.
    assert!(
        sim.a.network().link_quality(&peer).is_some(),
        "the sender opened a link"
    );
    assert_shares(counts);
}

#[test]
fn prio_2_control_goes_first_under_sustained_load() {
    let mut sim = Bottleneck::new(43, false);
    let mut counts = [0; 4];
    for round in 0_u8..20 {
        sim.top_up();
        sim.net.run_for(STEP);
        sim.drain(&mut counts);
        let mark = Bytes::from(vec![round; 10]);
        now(sim
            .a
            .network()
            .send(&sim.to_b, Priority::Control, mark.clone()))
        .unwrap();
        // The frame in flight arrives, then control is next.
        sim.net.run_for(FRAME_TIME * 2);
        let mut control = None;
        while let Some(message) = sim.at_b.try_recv() {
            if message.class == Priority::Control {
                control = Some(message.payload);
            }
        }
        assert_eq!(control, Some(mark), "round {round}");
    }
    assert!(counts.iter().all(|count| *count > 0), "{counts:?}");
}
