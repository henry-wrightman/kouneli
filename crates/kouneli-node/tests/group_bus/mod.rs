//! Three engines sharing one interface, as on a LoRa channel, for the group
//! sender's tests: node 0 sends, nodes 1 and 2 are members, and all three
//! have defined the group and exchanged keys.

use core::time::Duration;

use kouneli_core::Inbound;
use kouneli_mode::FIRST_SPREAD_MS;
use kouneli_node::{AirTiming, Capabilities, Engine};
use kouneli_route::{Millis, RouterConfig};
use kouneli_types::limits::MTU;
use kouneli_types::{Aspect, Destination, GroupId, Priority, SendError, SendReceipt};
use kouneli_wire::{DestinationType, NameHash, Packet, destination_hash};

use super::common::{LINK, NOW, aspect, engine_with, pump};

pub const GROUP: GroupId = GroupId::from_bytes([7; 16]);
/// When the bus is ready: keys made, sent and accepted.
pub const READY: Millis = Millis(NOW.0 + 3 * FIRST_SPREAD_MS);

pub type Results = Vec<(Destination, Result<SendReceipt, SendError>)>;

pub fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

pub fn is_group_packet(bytes: &[u8]) -> bool {
    Packet::parse(bytes, MTU).is_ok_and(|p| p.flags.destination_type == DestinationType::Group)
}

/// How the bus is built.
#[derive(Default)]
pub struct Options {
    /// The sender's routing settings.
    pub sender: RouterConfig,
    /// A second destination of node 1's in the group, by this aspect.
    pub extra: Option<&'static str>,
}

/// The sender, two members, and the group's members in ascending order.
pub struct Bus {
    pub nodes: Vec<Engine>,
    pub members: Vec<Destination>,
    /// Each node's stream, so single packets to it are delivered and proven.
    pub streams: Vec<Inbound>,
}

/// Each frame `node` has waiting at `at`, reported on the air as it is
/// taken, as its driver would report it.
pub fn take(node: &mut Engine, at: Millis) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    while let Some((interface, bytes)) = node.next_frame(at) {
        node.frame_sent(interface, &bytes, at);
        frames.push(bytes);
    }
    frames
}

/// Each frame `nodes[from]` has waiting at `at`, as every other node hears
/// it, unless `deaf` says that node is out of range of it.
pub fn hear(
    nodes: &mut [Engine],
    from: usize,
    at: Millis,
    deaf: &impl Fn(usize, &[u8]) -> bool,
) -> usize {
    let frames = take(&mut nodes[from], at);
    for bytes in &frames {
        for (to, node) in nodes.iter_mut().enumerate() {
            if to != from && !deaf(to, bytes) {
                node.receive(LINK, bytes, at);
            }
        }
    }
    frames.len()
}

impl Bus {
    pub fn new() -> Self {
        Self::build(Options::default())
    }

    pub fn build(options: Options) -> Self {
        let configs = [
            options.sender,
            RouterConfig::default(),
            RouterConfig::default(),
        ];
        let (mut nodes, inboxes): (Vec<Engine>, Vec<_>) = (1..=3)
            .zip(configs)
            .map(|(seed, config)| engine_with(seed, config))
            .unzip();
        // The two-node helper clears the first pair's opening frames.
        let (first, rest) = nodes.split_at_mut(1);
        pump(&mut first[0], &mut rest[0]);
        let timing = AirTiming::new(ms(100), ms(10), ms(800), None).unwrap();
        let mut members = Vec::new();
        let mut streams = Vec::new();
        for (node, inboxes) in nodes.iter_mut().zip(&inboxes) {
            node.set_kouneli_mode(Capabilities::GROUPS, NOW);
            let own = node.register(&aspect(), NOW);
            members.push(own);
            streams.push(inboxes.stream(own, &aspect()));
            assert!(node.set_air_timing(LINK, timing));
        }
        if let Some(extra) = options.extra {
            members.push(nodes[1].register(&Aspect::new(extra).unwrap(), NOW));
        }
        members.sort();
        let mut bus = Self {
            nodes,
            members,
            streams,
        };
        bus.settle(NOW);
        let members = bus.members.clone();
        for node in &mut bus.nodes {
            node.define_group(GROUP, &members, NOW);
        }
        bus.run(Millis(NOW.0 + FIRST_SPREAD_MS));
        bus.run(Millis(NOW.0 + 2 * FIRST_SPREAD_MS));
        bus
    }

    pub fn settle(&mut self, at: Millis) {
        self.settle_but(at, &|_, _| false);
    }

    pub fn settle_but(&mut self, at: Millis, deaf: &impl Fn(usize, &[u8]) -> bool) {
        while (0..self.nodes.len())
            .map(|from| hear(&mut self.nodes, from, at, deaf))
            .sum::<usize>()
            > 0
        {}
    }

    pub fn run(&mut self, at: Millis) {
        for node in &mut self.nodes {
            node.tick(at);
        }
        self.settle(at);
    }

    /// Node `node`'s destination for `aspect` in the group.
    pub fn own_as(&self, node: usize, aspect: &Aspect) -> Destination {
        destination_hash(&NameHash::of(aspect), &self.nodes[node].identity())
    }

    pub fn own(&self, node: usize) -> Destination {
        self.own_as(node, &aspect())
    }

    /// Node 0's group send to `members`.
    pub fn send_to(&mut self, members: &[Destination], at: Millis) -> Option<Results> {
        self.nodes[0].send_group(&GROUP, members, Priority::Consensus, b"proposal", at)
    }

    /// Node 0's group send to nodes 1 and 2.
    pub fn send(&mut self, at: Millis) -> Option<Results> {
        let others = [self.own(1), self.own(2)];
        self.send_to(&others, at)
    }

    /// Runs the bus every 10 ms from `from` to `to`.
    pub fn step(&mut self, from: u64, to: u64, deaf: &impl Fn(usize, &[u8]) -> bool) {
        for t in (from..=to).step_by(10) {
            self.settle_but(Millis(t), deaf);
        }
    }
}

/// The receipts in `results`, by member.
pub fn receipts(results: Results) -> Vec<(Destination, SendReceipt)> {
    results.into_iter().map(|(d, r)| (d, r.unwrap())).collect()
}
