//! The vectors over real nodes (decision register D33): runner nodes on one
//! Tokio runtime, every pair joined by a TCP connection on the loopback
//! address.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{
    AnnounceDataError, Announces, Aspect, Destination, GroupError, GroupId, HeardAnnounce,
    IdentityHash, Inbound, InboundConfig, Network, Priority, SendError, SendOptions,
};
use kouneli_iface::TcpConfig;
use kouneli_runner::NodeOptions;
use tokio::runtime::Runtime;

use crate::support::{self, TestNode};
use kouneli_vectors::{Case, Harness};

/// How often waits look again, and how long they may take in all.
const POLL: Duration = Duration::from_millis(10);
const WAIT_MAX: Duration = Duration::from_secs(10);
/// Quiet checks in a row that count as settled: a frame received may yet
/// cause a reply.
const QUIET_CHECKS: usize = 2;

pub struct NodeHarness {
    runtime: Runtime,
    nodes: BTreeMap<String, TestNode>,
    streams: BTreeMap<(String, String), Inbound>,
    announce_streams: BTreeMap<(String, String), Announces>,
    registered: BTreeSet<(String, String)>,
}

impl NodeHarness {
    pub fn new(case: &Case) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let capacity = case
            .inbound_capacity
            .unwrap_or_else(|| InboundConfig::default().default_capacity());
        let nodes: BTreeMap<String, TestNode> = runtime.block_on(async {
            let mut nodes = BTreeMap::new();
            for name in &case.nodes {
                let inbound = InboundConfig::new(capacity, InboundConfig::default().total_bytes());
                let node = support::start_with(inbound, NodeOptions::default());
                nodes.insert(name.clone(), node);
            }
            let all: Vec<&TestNode> = nodes.values().collect();
            for (i, listener) in all.iter().enumerate() {
                let any = "127.0.0.1:0".parse().unwrap();
                let addr = listener.listen(any, TcpConfig::default()).await.unwrap();
                for dialler in all.iter().take(i) {
                    dialler.dial(addr, TcpConfig::default());
                }
            }
            nodes
        });
        let harness = Self {
            runtime,
            nodes,
            streams: BTreeMap::new(),
            announce_streams: BTreeMap::new(),
            registered: BTreeSet::new(),
        };
        let peers = harness.nodes.len().checked_sub(1).unwrap();
        harness.wait_until(|nodes| nodes.values().all(|node| node.interfaces() == peers));
        harness
    }

    fn node(&self, name: &str) -> &TestNode {
        &self.nodes[name]
    }

    /// Lets the nodes run until `done` holds, for at most [`WAIT_MAX`].
    fn wait_until(&self, mut done: impl FnMut(&BTreeMap<String, TestNode>) -> bool) {
        let tries = WAIT_MAX.as_millis().checked_div(POLL.as_millis()).unwrap();
        for _ in 0..tries {
            if done(&self.nodes) {
                return;
            }
            self.runtime
                .block_on(async { tokio::time::sleep(POLL).await });
        }
        panic!("timed out waiting for the nodes");
    }
}

impl Harness for NodeHarness {
    fn subscribe(&mut self, node: &str, aspect: &Aspect) {
        let stream = self.node(node).network().subscribe(aspect);
        self.streams
            .insert((node.to_owned(), aspect.to_string()), stream);
    }

    async fn destination(&mut self, node: &str, aspect: &Aspect) -> Destination {
        let destination = self.node(node).register(aspect);
        if self
            .registered
            .insert((node.to_owned(), aspect.to_string()))
        {
            let owner = node.to_owned();
            self.wait_until(|nodes| {
                nodes
                    .iter()
                    .filter(|(name, _)| **name != owner)
                    .all(|(_, other)| other.knows_path(&destination))
            });
        }
        destination
    }

    fn max_payload(&self, from: &str, to: &Destination) -> usize {
        self.node(from).network().max_payload(to)
    }

    fn send(
        &mut self,
        from: &str,
        to: &Destination,
        class: Priority,
        payload: Vec<u8>,
        hold: Duration,
    ) -> Result<(), SendError> {
        let network = self.node(from).network();
        let payload = Bytes::from(payload);
        // A plain send goes through `send`, so both calls are covered.
        let sent = if hold.is_zero() {
            self.runtime.block_on(network.send(to, class, payload))
        } else {
            let options = SendOptions::new().hold(hold);
            self.runtime
                .block_on(network.send_with(to, class, payload, &options))
        };
        sent.map(|_| ())
    }

    /// Waits until no node has a frame queued or a link busy, and every
    /// frame handed to an interface has been taken by its peer: each pair
    /// shares one point-to-point connection, so the totals match exactly
    /// when nothing is in flight.
    async fn settle(&mut self) {
        let mut quiet = 0_usize;
        self.wait_until(|nodes| {
            let idle = nodes
                .values()
                .all(|node| node.inspect(|engine| engine.queued() == 0 && !engine.links_busy()));
            let (sent, received) = nodes
                .values()
                .map(|node| node.traffic())
                .fold((0_u64, 0_u64), |(s, r), (a, b)| {
                    (s.checked_add(a).unwrap(), r.checked_add(b).unwrap())
                });
            quiet = if idle && sent == received {
                quiet.checked_add(1).unwrap()
            } else {
                0
            };
            quiet >= QUIET_CHECKS
        });
    }

    fn drain(&mut self, node: &str, aspect: &Aspect) -> (Vec<Vec<u8>>, u64) {
        kouneli_vectors::drain(&self.streams[&(node.to_owned(), aspect.to_string())])
    }

    fn link_quality(&self, node: &str, peer: &str) -> bool {
        let peer = self.node(peer).network().local_identity();
        self.node(node).network().link_quality(&peer).is_some()
    }

    fn define_group(&mut self, node: &str, members: &[Destination]) -> Result<GroupId, GroupError> {
        self.node(node).network().define_group(members)
    }

    fn forget_group(&mut self, node: &str, group: &GroupId) {
        self.node(node).network().forget_group(group);
    }

    fn send_group(
        &mut self,
        from: &str,
        group: &GroupId,
        class: Priority,
        payload: Vec<u8>,
    ) -> Result<Vec<(Destination, bool)>, SendError> {
        let network = self.node(from).network();
        let sending = network.send_group(group, class, Bytes::from(payload));
        let receipt = self.runtime.block_on(sending)?;
        Ok(receipt
            .members()
            .iter()
            .map(|(to, result)| (*to, result.is_ok()))
            .collect())
    }

    fn set_announce_data(
        &mut self,
        node: &str,
        aspect: &Aspect,
        data: Vec<u8>,
    ) -> Result<(), AnnounceDataError> {
        let network = self.node(node).network();
        network.set_announce_data(aspect, Bytes::from(data))
    }

    fn announces(&mut self, node: &str, aspect: &Aspect) -> Result<(), AnnounceDataError> {
        let stream = self.node(node).network().announces(aspect)?;
        let key = (node.to_owned(), aspect.to_string());
        self.announce_streams.insert(key, stream);
        Ok(())
    }

    fn drain_announces(&mut self, node: &str, aspect: &Aspect) -> (Vec<HeardAnnounce>, u64) {
        let key = (node.to_owned(), aspect.to_string());
        kouneli_vectors::drain_announces(&self.announce_streams[&key])
    }

    fn identity(&self, node: &str) -> IdentityHash {
        self.node(node).network().local_identity()
    }
}
