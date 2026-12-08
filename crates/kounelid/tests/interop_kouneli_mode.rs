//! Interop with the pinned reference while Kouneli mode is on (ADR 0013, ADR
//! 0016, D90, invariant COMPAT-1): what has to hold before a node offers it
//! outside tests.
//!
//! - The reference takes Kouneli's announces that open with the capability
//!   field, with stamping on, and `ami.node`'s too.
//! - A reference transport node carries `ami.node`'s announce and the key
//!   messages between two Kouneli nodes.
//! - The reference ignores a group packet addressed to its own destination
//!   and a group proof: nothing reaches its application, and it logs no
//!   exception and goes on answering.
//!
//! The tests need the reference installed by `interop/setup.sh`, so they are
//! ignored by default:
//!
//! ```text
//! KOUNELI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p kounelid --test interop_kouneli_mode -- --ignored
//! ```
//!
//! The key exchange can take twelve minutes: a node sends each member's
//! first key at a random time within ten (D88).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

#[expect(dead_code, reason = "each interop test file uses part of the rig")]
mod rig;

use std::future::Future;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use bytes::Bytes;
use kouneli_core::{Aspect, Destination, InboundConfig, Network, Priority, SendError};
use kouneli_iface::{FrameDecoder, TcpConfig, encode_frame};
use kouneli_node::{IdentityKeys, Millis};
use kouneli_runner::emission::EmissionStore;
use kouneli_runner::{Node, NodeOptions};
use rig::{Amid, Dir, Reference, WAIT, field, free_port, wait_within};
use tokio::time::sleep;

/// The field an announce opens with while the node offers *groups*: a zero
/// byte, `ami`, version 1, and the capabilities, 1 (ADR 0013).
const FIELD: &str = "00616d69010001";

/// `ami.node`'s destination, as `kounelid status` gives it.
fn kouneli_node(kounelid: &Amid) -> String {
    let status = kounelid.status();
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("kouneli_node "));
    line.expect("no kouneli_node in the status").to_owned()
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_takes_both_announces_with_the_field_with_stamping_on() {
    if rig::android::serial().is_some() {
        eprintln!("skipped: the rig app takes no flags");
        return;
    }
    let kounelid = Amid::start_with(&["--kouneli-mode"]);
    let reference = Reference::start_flagged(kounelid.port, &["--stamping"]);
    let mut wanted = vec![kounelid.destination.clone(), kouneli_node(&kounelid)];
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

/// A node in this process offering Kouneli mode, with links off as on LoRa.
/// Fields drop in order: the node stops before its directory goes.
struct Local {
    node: Node,
    _dir: Dir,
}

fn local() -> Local {
    let dir = Dir::new("kouneli-mode");
    let store = EmissionStore::open(&dir.0).unwrap();
    let options = NodeOptions::default().kouneli_mode(true).open_links(false);
    let keys = IdentityKeys::generate().unwrap();
    let node = Node::start_with(keys, InboundConfig::default(), options, store).unwrap();
    Local { node, _dir: dir }
}

fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
}

#[test]
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_a_reference_transport_node_carries_kouneli_node_and_group_keys() {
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

/// A group packet as Kouneli sends one: header type 1, broadcast, destination
/// type *group*, data (spec §6, ADR 0016), addressed to `to`.
fn group_packet(to: &[u8; 16]) -> Vec<u8> {
    let mut packet = vec![0b0000_0100, 0];
    packet.extend_from_slice(to);
    packet.push(0);
    packet.extend(std::iter::repeat_n(0xa5, 448));
    packet
}

/// A group proof as Kouneli sends one: a proof addressed to a packet hash cut
/// to 16 bytes, carrying a signature and a rank.
fn group_proof() -> Vec<u8> {
    let mut packet = vec![0b0000_0011, 0];
    packet.extend_from_slice(&[0x3c; 16]);
    packet.push(0);
    packet.extend(std::iter::repeat_n(0x11, 65));
    packet
}

/// `rnstransport.path.request`'s plain destination
/// (`kouneli_wire::path_request_destination`, D44).
const PATH_REQUEST: &str = "6b9f66014d9853faab220fba47d02761";

/// A path request for `wanted`, from a node that doesn't relay: a plain
/// broadcast with the destination wanted and a tag.
fn path_request(wanted: &Destination) -> Vec<u8> {
    let mut packet = vec![0b0000_1000, 0];
    packet.extend_from_slice(&unhex(PATH_REQUEST));
    packet.push(0);
    packet.extend_from_slice(wanted.as_bytes());
    packet.extend_from_slice(&[0x77; 16]);
    packet
}

/// Whether a path answer for `of` comes back on `stream` within [`WAIT`]:
/// an announce of it with the path-response context, 0x0B (D44), which
/// the rebroadcasts of its announce don't carry.
fn path_answer_comes_back(stream: &mut TcpStream, of: &Destination) -> bool {
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let mut frames = FrameDecoder::new(600);
    let mut buf = [0; 1_024];
    let until = Instant::now().checked_add(WAIT).unwrap();
    while Instant::now() < until {
        let Ok(read) = stream.read(&mut buf) else {
            continue;
        };
        if frames.push(&buf[..read]).iter().any(|f| path_answer(f, of)) {
            return true;
        }
    }
    false
}

/// Whether `frame` is an announce of `of` answering a path request: its
/// destination and context follow the flags and hops, after a transport ID
/// with header type 2.
fn path_answer(frame: &[u8], of: &Destination) -> bool {
    let (destination, context) = if frame[0] & 0b0100_0000 == 0 {
        (&frame[2..18], frame[18])
    } else {
        (&frame[18..34], frame[34])
    };
    frame[0] & 0b11 == 1 && destination == of.as_bytes() && context == 0x0B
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
#[ignore = "needs the reference: KOUNELI_INTEROP_PYTHON=$(interop/setup.sh)"]
fn compat_1_the_reference_ignores_a_group_packet_to_its_own_address_and_a_group_proof() {
    let port = free_port();
    let mut reference = Reference::start_transport_server(port);
    run(async {
        let b = local();
        let at_b = b.node.register(&aspect());
        b.node
            .dial(([127, 0, 0, 1], port).into(), TcpConfig::default());
        let b_hex = at_b.to_string();
        next_event(&reference, "announce", |l| field(l, "destination") == b_hex).await;
        // Straight to the reference, on a connection of their own: a group
        // packet to the address of its own destination, which is a single
        // one, and a group proof.
        let own = unhex(&reference.destination);
        let mut injector = TcpStream::connect(("127.0.0.1", port)).unwrap();
        for packet in [group_packet(&own), group_proof()] {
            injector.write_all(&encode_frame(&packet)).unwrap();
        }
        // It read them: it answers a path request sent after them.
        injector
            .write_all(&encode_frame(&path_request(&at_b)))
            .unwrap();
        assert!(
            path_answer_comes_back(&mut injector, &at_b),
            "no path answer"
        );
        for line in reference.events.try_iter() {
            assert!(!line.contains("\"event\": \"packet\""), "{line}");
        }
        let log = reference.log();
        assert!(!log.contains("Traceback"), "{log}");
        // And a single packet from Kouneli still reaches it.
        reference.command(r#"{"cmd": "announce"}"#);
        let to = Destination::from_bytes(own);
        send_when_known(&b.node, &to, b"after").await;
        let got = next_event(&reference, "packet", |_| true).await;
        assert!(field(&got, "data").ends_with(&rig::hex(b"after")), "{got}");
    });
}

/// The reference's next `event` that `wanted` accepts, within [`WAIT`]. It
/// polls rather than blocks, so the node's driver, on this runtime, keeps
/// running.
async fn next_event(reference: &Reference, event: &str, wanted: impl Fn(&str) -> bool) -> String {
    let tag = format!("\"event\": \"{event}\"");
    for _ in 0..(WAIT.as_millis() / 10) {
        let line = reference
            .events
            .try_iter()
            .find(|l| l.contains(&tag) && wanted(l));
        if let Some(line) = line {
            return line;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("no {event} at the reference");
}

fn unhex(text: &str) -> [u8; 16] {
    let bytes: Vec<u8> = text
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    bytes.try_into().unwrap()
}
