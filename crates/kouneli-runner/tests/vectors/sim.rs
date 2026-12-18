//! The vectors over the simulator backend (decision register D37): every
//! node joined to every other by a lossless link.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{
    AnnounceDataError, Announces, Aspect, Destination, GroupError, GroupId, HeardAnnounce,
    IdentityHash, Inbound, InboundConfig, Network, Priority, SendError, SendOptions,
};
use kouneli_sim::{LinkConfig, SimNet, SimNode};

use kouneli_vectors::{Case, Harness};

pub struct SimHarness {
    net: SimNet,
    nodes: BTreeMap<String, SimNode>,
    streams: BTreeMap<(String, String), Inbound>,
    announce_streams: BTreeMap<(String, String), Announces>,
    registered: BTreeSet<(String, String)>,
}

impl SimHarness {
    pub fn new(case: &Case) -> Self {
        let mut net = SimNet::new(1);
        let capacity = case
            .inbound_capacity
            .unwrap_or_else(|| InboundConfig::default().default_capacity());
        let nodes: BTreeMap<String, SimNode> = case
            .nodes
            .iter()
            .map(|name| {
                let inbound = InboundConfig::new(capacity, InboundConfig::default().total_bytes());
                (name.clone(), net.add_node(inbound).unwrap())
            })
            .collect();
        let all: Vec<&SimNode> = nodes.values().collect();
        for (i, a) in all.iter().enumerate() {
            for b in all.iter().skip(i.checked_add(1).unwrap()) {
                net.connect(a, b, LinkConfig::new(64, 500)).unwrap();
            }
        }
        assert!(net.settle());
        Self {
            net,
            nodes,
            streams: BTreeMap::new(),
            announce_streams: BTreeMap::new(),
            registered: BTreeSet::new(),
        }
    }

    fn node(&self, name: &str) -> &SimNode {
        &self.nodes[name]
    }
}

impl Harness for SimHarness {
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
            assert!(self.net.settle(), "the announce reached every node");
            let now = kouneli_node::Millis(u64::try_from(self.net.now().as_millis()).unwrap());
            for (name, other) in &self.nodes {
                let knows = other
                    .network()
                    .backend()
                    .engine()
                    .knows_path(&destination, now);
                assert!(name == node || knows, "{name} has no path to {node}");
            }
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
            kouneli_vectors::ready(network.send(to, class, payload))
                .expect("sends are ready at once")
        } else {
            let options = SendOptions::new().hold(hold);
            kouneli_vectors::ready(network.send_with(to, class, payload, &options))
                .expect("sends are ready at once")
        };
        sent.map(|_| ())
    }

    async fn settle(&mut self) {
        assert!(self.net.settle(), "settled");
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
        let receipt = kouneli_vectors::ready(sending).expect("sends are ready at once")?;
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
