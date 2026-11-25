//! A running node's handle passes group calls through to the node (spec
//! §12, ADR 0011): a group it defines can be sent to until it is forgotten.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use kouneli_core::{Destination, InboundConfig, Network, Priority, SendError};
use kouneli_runner::NodeOptions;
use bytes::Bytes;

#[test]
fn a_handle_defines_sends_to_and_forgets_a_group() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let node = support::start_with(InboundConfig::default(), NodeOptions::default());
        let network = node.network();
        let member = Destination::from_bytes([7; 16]);
        let group = network.define_group(&[member]).unwrap();
        let sent = network
            .send_group(&group, Priority::Sync, Bytes::from_static(b"x"))
            .await
            .unwrap();
        let tried: Vec<Destination> = sent.members().iter().map(|(to, _)| *to).collect();
        assert_eq!(tried, [member]);
        network.forget_group(&group);
        let after = network
            .send_group(&group, Priority::Sync, Bytes::from_static(b"x"))
            .await;
        assert_eq!(after.err(), Some(SendError::UnknownGroup));
    });
}
