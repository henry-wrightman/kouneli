//! Interop with the pinned reference while Ami mode is on (ADR 0013, ADR
//! 0016, D90, invariant COMPAT-1): what has to hold before a node offers it
//! outside tests.
//!
//! - The reference takes Ami's announces that open with the capability
//!   field, with stamping on, and `ami.node`'s too.
//! - A reference transport node carries `ami.node`'s announce and the key
//!   messages between two Ami nodes.
//! - The reference ignores a group packet and a group proof: nothing reaches
//!   its application and nothing is passed on.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default:
//!
//! ```text
//! AMI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p amid --test interop_ami_mode -- --ignored
//! ```
//!
//! The key exchange can take twelve minutes: a node sends each member's
//! first key at a random time within ten (D88).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::future::Future;
use std::io::Write;
use std::net::TcpStream;
use std::time::Duration;

use ami_core::{Aspect, Destination, InboundConfig, Network, Priority, SendError};
use ami_iface::{TcpConfig, encode_frame};
use ami_node::{IdentityKeys, Millis};
use ami_runner::emission::EmissionStore;
use ami_runner::{Node, NodeOptions};
use bytes::Bytes;
use rig::{Amid, Dir, Reference, WAIT, field, wait_within};
use tokio::time::sleep;

/// The field an announce opens with while the node offers *groups*: a zero
/// byte, `ami`, version 1, and the capabilities, 1 (ADR 0013).
const FIELD: &str = "00616d69010001";

/// `ami.node`'s destination, as `amid status` gives it.
fn ami_node(amid: &Amid) -> String {
    let status = amid.status();
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("ami_node "));
    line.expect("no ami_node in the status").to_owned()
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_takes_both_announces_with_the_field_with_stamping_on() {
    if rig::android::serial().is_some() {
        eprintln!("skipped: the rig app takes no flags");
        return;
    }
    let amid = Amid::start_with(&["--ami-mode"]);
    let reference = Reference::start_flagged(amid.port, &["--stamping"]);
    let mut wanted = vec![amid.destination.clone(), ami_node(&amid)];
    while !wanted.is_empty() {
        let heard = wait_within(&reference.events, WAIT, |line| {
            line.contains("\"event\": \"announce\"") && wanted.contains(&field(line, "destination"))
        })
        .unwrap_or_else(|| panic!("the reference never took {wanted:?}"));
        assert!(field(&heard, "app_data").starts_with(FIELD), "{heard}");
        wanted.retain(|d| *d != field(&heard, "destination"));
    }
}

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// A node in this process offering Ami mode, with links off as on LoRa.
/// Fields drop in order: the node stops before its directory goes.
struct Local {
    node: Node,
    _dir: Dir,
}

fn local() -> Local {
    let dir = Dir::new("ami-mode");
    let store = EmissionStore::open(&dir.0).unwrap();
    let options = NodeOptions::default().ami_mode(true).open_links(false);
    let keys = IdentityKeys::generate().unwrap();
    let node = Node::start_with(keys, InboundConfig::default(), options, store).unwrap();
    Local { node, _dir: dir }
}

/// A TCP port on 127.0.0.1 that was free a moment ago.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn aspect() -> Aspect {
    Aspect::new("kizuna.zone").unwrap()
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_reference_transport_node_carries_ami_node_and_group_keys() {
    let port = free_port();
    let _reference = Reference::start_transport_server(port);
    run(async {
        let (a, b) = (local(), local());
        let members = [a.node.register(&aspect()), b.node.register(&aspect())];
        for node in [&a.node, &b.node] {
            node.dial(([127, 0, 0, 1], port).into(), TcpConfig::default());
            node.network().define_group(&members).unwrap();
        }
        let group = a.node.network().define_group(&members).unwrap();
        // No key has been rotated, so any time gives the current key's
        // members.
        let done = |node: &Node, other: &Destination| {
            node.inspect(|e| {
                e.group_keys_held(&group) == 1 && e.group_expected(&group, Millis(0)) == [*other]
            })
        };
        for _ in 0..(15 * 60) {
            if done(&a.node, &members[1]) && done(&b.node, &members[0]) {
                return;
            }
            sleep(Duration::from_secs(1)).await;
        }
        panic!("the keys never crossed the reference");
    });
}

/// A group packet as Ami sends one: header type 1, broadcast, destination
/// type *group*, data (spec §6, ADR 0016), to an address no one has.
fn group_packet() -> Vec<u8> {
    let mut packet = vec![0b0000_0100, 0];
    packet.extend_from_slice(&[0x5a; 16]);
    packet.push(0);
    packet.extend(std::iter::repeat_n(0xa5, 448));
    packet
}

/// A group proof as Ami sends one: a proof addressed to a packet hash cut
/// to 16 bytes, carrying a signature and a rank.
fn group_proof() -> Vec<u8> {
    let mut packet = vec![0b0000_0011, 0];
    packet.extend_from_slice(&[0x3c; 16]);
    packet.push(0);
    packet.extend(std::iter::repeat_n(0x11, 65));
    packet
}

/// Sends to `to` once a path is known, for at most [`WAIT`].
async fn send_when_known(from: &Node, to: &Destination, payload: &'static [u8]) {
    let network = from.network();
    for _ in 0..(WAIT.as_millis() / 10) {
        let sending = network.send(to, Priority::Consensus, Bytes::from_static(payload));
        match sending.await {
            Err(SendError::NoPath) => sleep(Duration::from_millis(10)).await,
            result => return drop(result.unwrap()),
        }
    }
    panic!("no path to the reference");
}

#[test]
#[ignore = "needs the reference: AMI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_ignores_group_packets_and_proofs_and_passes_none_on() {
    let port = free_port();
    let mut reference = Reference::start_transport_server(port);
    run(async {
        let b = local();
        b.node.register(&aspect());
        b.node
            .dial(([127, 0, 0, 1], port).into(), TcpConfig::default());
        sleep(Duration::from_secs(3)).await;
        let received = b.node.traffic().1;
        let mut injector = TcpStream::connect(("127.0.0.1", port)).unwrap();
        for packet in [group_packet(), group_proof()] {
            injector.write_all(&encode_frame(&packet)).unwrap();
        }
        sleep(Duration::from_secs(3)).await;
        assert_eq!(b.node.traffic().1, received, "passed on to another node");
        for line in reference.events.try_iter() {
            assert!(!line.contains("\"event\": \"packet\""), "{line}");
            assert!(!line.contains("\"event\": \"error\""), "{line}");
        }
        // And it still works: a single packet from Ami reaches it.
        reference.command(r#"{"cmd": "announce"}"#);
        let to = Destination::from_bytes(unhex(&reference.destination));
        send_when_known(&b.node, &to, b"after").await;
        let got = next_packet(&reference).await;
        assert!(field(&got, "data").ends_with(&rig::hex(b"after")), "{got}");
    });
}

/// The reference's next `packet` event, within [`WAIT`]. It polls rather
/// than blocks, so the node's driver, on this runtime, keeps running.
async fn next_packet(reference: &Reference) -> String {
    for _ in 0..(WAIT.as_millis() / 10) {
        let line = reference
            .events
            .try_iter()
            .find(|l| l.contains("\"event\": \"packet\""));
        if let Some(line) = line {
            return line;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing reached the reference");
}

fn unhex(text: &str) -> [u8; 16] {
    let bytes: Vec<u8> = text
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    bytes.try_into().unwrap()
}
