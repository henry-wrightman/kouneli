//! The runner marks a browser's connection as the gateway's as it opens it
//! (spec §7, ADR 0014, D117), so it shares the gateway's budgets; other
//! interfaces keep only their own. It marks radios too, which browsers'
//! announces aren't relayed onto (D135).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::time::Duration;

use kouneli_core::InboundConfig;
use kouneli_iface::{Interface, InterfaceKind};
use kouneli_runner::NodeOptions;
use tokio::time::sleep;

#[test]
fn a_websocket_interface_shares_the_gateways_budgets() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let node = support::start_with(InboundConfig::default(), NodeOptions::default());
        let (browser, peer) = (node.interface_id(), node.interface_id());
        let (websocket, _uplink, _outgoing) = Interface::driven(browser, InterfaceKind::WebSocket);
        let (tcp, _peer_uplink, _peer_outgoing) = Interface::driven(peer, InterfaceKind::Tcp);
        node.add_interface(websocket).unwrap();
        node.add_interface(tcp).unwrap();
        for _ in 0..500 {
            if node.interfaces() == 2 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(node.interfaces(), 2);
        assert!(node.inspect(|engine| engine.is_gateway(browser)));
        assert!(!node.inspect(|engine| engine.is_gateway(peer)));
    });
}

#[test]
fn radio_interfaces_are_marked_so_browsers_announces_stay_off_them() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let node = support::start_with(InboundConfig::default(), NodeOptions::default());
        let kinds = [
            (InterfaceKind::Rnode, true),
            (InterfaceKind::Kiss, true),
            (InterfaceKind::Bluetooth, true),
            (InterfaceKind::Tcp, false),
            (InterfaceKind::Udp, false),
            (InterfaceKind::WebSocket, false),
        ];
        let mut held = Vec::new();
        let mut ids = Vec::new();
        for (kind, radio) in kinds {
            let id = node.interface_id();
            let (interface, uplink, outgoing) = Interface::driven(id, kind);
            node.add_interface(interface).unwrap();
            held.push((uplink, outgoing));
            ids.push((id, radio));
        }
        for _ in 0..500 {
            if node.interfaces() == kinds.len() {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(node.interfaces(), kinds.len());
        for (id, radio) in ids {
            assert_eq!(node.inspect(|engine| engine.is_radio(id)), radio, "{id:?}");
        }
    });
}
