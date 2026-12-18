//! The API vectors end to end in a browser (ADR 0014, D142): each case's
//! nodes are browser nodes in headless Chrome, each with one WebSocket to a
//! real `kounelid --gateway`, which relays between them. `just
//! vectors-browser-test` builds this with the gateway's URL in
//! `KOUNELI_GATEWAY` and runs each vector file against a fresh gateway.

#![cfg(target_arch = "wasm32")]

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

// In a test module, so Clippy lets the tests unwrap and index.
#[cfg(test)]
mod vectors {
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Duration;

    use bytes::Bytes;
    use js_sys::{Function, Promise, Reflect};
    use kouneli_core::{
        AnnounceDataError, Announces, Aspect, Destination, GroupError, GroupId, HeardAnnounce,
        IdentityHash, Inbound, InboundConfig, Network as _, Priority, SendError, SendOptions,
    };
    use kouneli_vectors::{Case, Harness, cases_in, ready, run};
    use kouneli_wasm::{BrowserNode, ConnectionState};
    use wasm_bindgen::JsValue;
    use wasm_bindgen_futures::JsFuture;
    use wasm_bindgen_test::wasm_bindgen_test;

    /// How often waits look again, and how long they may take in all.
    const POLL_MS: u32 = 20;
    const WAIT_MAX_MS: f64 = 30_000.0;
    /// How long every node's traffic must stay still to count as settled.
    const QUIET_MS: f64 = 500.0;

    async fn sleep(ms: u32) {
        let promise = Promise::new(&mut |resolve, _| {
            let set: Function = Reflect::get(&js_sys::global(), &"setTimeout".into())
                .unwrap()
                .into();
            set.call2(&JsValue::NULL, &resolve, &ms.into()).unwrap();
        });
        JsFuture::from(promise).await.unwrap();
    }

    /// Waits until `done` holds, failing after [`WAIT_MAX_MS`].
    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        let end = js_sys::Date::now() + WAIT_MAX_MS;
        while !done() {
            assert!(js_sys::Date::now() < end, "timed out waiting for {what}");
            sleep(POLL_MS).await;
        }
    }

    struct BrowserHarness {
        nodes: BTreeMap<String, BrowserNode>,
        streams: BTreeMap<(String, String), Inbound>,
        announce_streams: BTreeMap<(String, String), Announces>,
        registered: BTreeSet<(String, String)>,
    }

    impl BrowserHarness {
        /// A browser node for each of the case's nodes, each connected to
        /// the gateway at `url`.
        async fn new(case: &Case, url: &str) -> Self {
            let total = InboundConfig::default().total_bytes();
            let capacity = case
                .inbound_capacity
                .unwrap_or_else(|| InboundConfig::default().default_capacity());
            let mut nodes = BTreeMap::new();
            for name in &case.nodes {
                let node = BrowserNode::start(InboundConfig::new(capacity, total)).unwrap();
                node.connect(url).unwrap();
                nodes.insert(name.clone(), node);
            }
            until("the gateway connections", || {
                nodes
                    .values()
                    .all(|node| node.connection() == ConnectionState::Open)
            })
            .await;
            Self {
                nodes,
                streams: BTreeMap::new(),
                announce_streams: BTreeMap::new(),
                registered: BTreeSet::new(),
            }
        }

        fn node(&self, name: &str) -> &BrowserNode {
            &self.nodes[name]
        }

        /// Fails unless every node's connection is still open and nothing
        /// was lost on it or dropped as it arrived: a lost frame or closed
        /// connection stills the traffic counts, which would let a settle
        /// end early and an expectation of nothing pass untested.
        fn assert_healthy(&self, when: &str) {
            for (name, node) in &self.nodes {
                assert_eq!(node.connection(), ConnectionState::Open, "{name} {when}");
                assert_eq!(node.connection_losses(), (0, 0, 0), "{name} {when}");
                assert_eq!(node.packets_dropped(), 0, "{name} {when}");
            }
        }

        /// Stops every node and waits for their connections to close, so
        /// the gateway's connection cap is free for the next case.
        async fn close(self) {
            for node in self.nodes.values() {
                node.shutdown();
            }
            let nodes = self.nodes;
            until("the connections to close", || {
                nodes
                    .values()
                    .all(|node| node.connection() == ConnectionState::None)
            })
            .await;
        }
    }

    impl Harness for BrowserHarness {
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
                let nodes = &self.nodes;
                until("every node to know the path", || {
                    nodes
                        .iter()
                        .filter(|(name, _)| name.as_str() != node)
                        .all(|(_, other)| other.knows_path(&destination))
                })
                .await;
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
                ready(network.send(to, class, payload))
            } else {
                let options = SendOptions::new().hold(hold);
                ready(network.send_with(to, class, payload, &options))
            };
            sent.expect("sends are ready at once").map(|_| ())
        }

        /// Waits until no node's traffic has moved for [`QUIET_MS`]: the
        /// gateway sits between the nodes, so their counts can't be matched
        /// as a point-to-point harness matches them.
        async fn settle(&mut self) {
            let traffic = |nodes: &BTreeMap<String, BrowserNode>| -> Vec<(u64, u64)> {
                nodes.values().map(BrowserNode::traffic).collect()
            };
            self.assert_healthy("before settling");
            let end = js_sys::Date::now() + WAIT_MAX_MS;
            let mut last = traffic(&self.nodes);
            let mut still_since = js_sys::Date::now();
            while js_sys::Date::now() - still_since < QUIET_MS {
                assert!(js_sys::Date::now() < end, "timed out waiting to settle");
                sleep(POLL_MS).await;
                let now = traffic(&self.nodes);
                if now != last {
                    last = now;
                    still_since = js_sys::Date::now();
                }
            }
            self.assert_healthy("after settling");
        }

        fn drain(&mut self, node: &str, aspect: &Aspect) -> (Vec<Vec<u8>>, u64) {
            kouneli_vectors::drain(&self.streams[&(node.to_owned(), aspect.to_string())])
        }

        fn link_quality(&self, node: &str, peer: &str) -> bool {
            let peer = self.node(peer).network().local_identity();
            self.node(node).network().link_quality(&peer).is_some()
        }

        fn define_group(
            &mut self,
            node: &str,
            members: &[Destination],
        ) -> Result<GroupId, GroupError> {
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
            let receipt = ready(sending).expect("sends are ready at once")?;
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

    /// Runs every case in the vector file `name` through the gateway.
    async fn file(name: &str) {
        let Some(url) = option_env!("KOUNELI_GATEWAY") else {
            panic!("built by `just vectors-browser-test`, which sets KOUNELI_GATEWAY");
        };
        let cases = cases_in(name).unwrap();
        assert!(!cases.is_empty(), "{name} has no cases");
        for case in &cases {
            let mut harness = BrowserHarness::new(case, url).await;
            let ran = run(case, &mut harness).await;
            harness.assert_healthy(&format!("at the end of {}", case.name));
            harness.close().await;
            ran.unwrap_or_else(|error| panic!("through the gateway: {error}"));
        }
    }

    #[wasm_bindgen_test]
    async fn api_2_browser_nodes_pass_announce_data() {
        file("announce-data.toml").await;
    }

    #[wasm_bindgen_test]
    async fn api_2_browser_nodes_pass_groups() {
        file("groups.toml").await;
    }

    #[wasm_bindgen_test]
    async fn api_2_browser_nodes_pass_hold() {
        file("hold.toml").await;
    }

    #[wasm_bindgen_test]
    async fn api_2_browser_nodes_pass_inbound_bounded() {
        file("inbound-bounded.toml").await;
    }

    #[wasm_bindgen_test]
    async fn api_2_browser_nodes_pass_payload_limit() {
        file("payload-limit.toml").await;
    }

    #[wasm_bindgen_test]
    async fn api_2_browser_nodes_pass_subscribe_and_peers() {
        file("subscribe-and-peers.toml").await;
    }

    /// The files the tests above run are every built-in file. The recipe
    /// runs each file's test by name and fails if none passed, so a new
    /// file without a test fails too.
    #[wasm_bindgen_test]
    fn every_file_has_a_test() {
        let tested = [
            "announce-data.toml",
            "groups.toml",
            "hold.toml",
            "inbound-bounded.toml",
            "payload-limit.toml",
            "subscribe-and-peers.toml",
        ];
        let files: Vec<&str> = kouneli_vectors::FILES
            .iter()
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(files, tested);
    }
}
