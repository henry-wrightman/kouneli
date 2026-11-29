//! How many interfaces a node tracks is an option (ADR 0017 decision 4,
//! D120): one past it is closed and counted, as when routing is full.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::time::Duration;

use kouneli_core::InboundConfig;
use kouneli_iface::{Interface, InterfaceKind};
use kouneli_runner::NodeOptions;
use tokio::time::sleep;

#[test]
fn a_node_tracks_as_many_interfaces_as_its_options_say() {
    assert_eq!(NodeOptions::default().max_interfaces, 64);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let options = NodeOptions::default().max_interfaces(1);
        let node = support::start_with(InboundConfig::default(), options);
        let (first, _first_uplink, _first_out) =
            Interface::driven(node.interface_id(), InterfaceKind::Tcp);
        let (second, _second_uplink, _second_out) =
            Interface::driven(node.interface_id(), InterfaceKind::Tcp);
        node.add_interface(first).unwrap();
        node.add_interface(second).unwrap();
        for _ in 0..500 {
            if node.interfaces_refused() == 1 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!((node.interfaces(), node.interfaces_refused()), (1, 1));
    });
}
