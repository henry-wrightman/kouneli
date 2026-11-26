//! The Bluetooth LE driver (ADR 0007): packets framed as on TCP, carried as
//! chunks that Kotlin moves over GATT with `push` and `pull`.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use kouneli_iface::{
    BluetoothConfig, BluetoothLink, BluetoothLinks, CHUNK_MAX, CHUNK_MIN, IfaceError, Interface,
    InterfaceKind, encode_frame,
};
use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;
use tokio::time::{sleep, timeout};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn links(idle: Duration, max_links: usize) -> BluetoothLinks {
    BluetoothLinks::new(BluetoothConfig { idle, max_links })
}

fn open(links: &BluetoothLinks, id: u32) -> (Interface, Arc<BluetoothLink>) {
    let (interface, link) = links.open(InterfaceId::new(id)).unwrap();
    (interface, Arc::new(link))
}

/// Moves every chunk `from` gives into `to`, as Kotlin does over GATT.
fn pump(from: &Arc<BluetoothLink>, to: &Arc<BluetoothLink>) {
    let (from, to) = (Arc::clone(from), Arc::clone(to));
    tokio::spawn(async move {
        while let Some(chunk) = from.pull().await {
            assert!((1..=from.chunk_size()).contains(&chunk.len()));
            if to.push(&chunk).is_err() {
                return;
            }
        }
    });
}

/// A packet of `len` bytes that needs escaping in places.
fn packet(len: usize) -> Vec<u8> {
    (0..len).map(|i| [0x7E, 0x7D, 0x01][i % 3]).collect()
}

async fn next(interface: &mut Interface) -> Vec<u8> {
    timeout(Duration::from_secs(5), interface.recv())
        .await
        .unwrap()
        .unwrap()
}

#[test]
fn packets_cross_in_chunks_both_ways() {
    run(async {
        let links = links(Duration::from_secs(600), 8);
        let (mut a, link_a) = open(&links, 1);
        let (mut b, link_b) = open(&links, 2);
        assert_eq!(a.kind(), InterfaceKind::Bluetooth);
        assert!(!InterfaceKind::Bluetooth.is_shared());
        link_b.set_chunk_size(CHUNK_MAX);
        pump(&link_a, &link_b);
        pump(&link_b, &link_a);

        a.send(packet(MTU)).unwrap();
        a.send(packet(19)).unwrap();
        b.send(packet(200)).unwrap();
        assert_eq!(next(&mut b).await, packet(MTU));
        assert_eq!(next(&mut b).await, packet(19));
        assert_eq!(next(&mut a).await, packet(200));
        assert_eq!((a.stats().bad_frames, b.stats().bad_frames), (0, 0));
    });
}

#[test]
fn the_chunk_size_is_kept_within_what_gatt_allows() {
    let links = links(Duration::from_secs(600), 8);
    let (_interface, link) = run(async { open(&links, 1) });
    assert_eq!(link.chunk_size(), CHUNK_MIN);
    link.set_chunk_size(1);
    assert_eq!(link.chunk_size(), CHUNK_MIN);
    link.set_chunk_size(514);
    assert_eq!(link.chunk_size(), 514.min(CHUNK_MAX));
    link.set_chunk_size(usize::MAX);
    assert_eq!(link.chunk_size(), CHUNK_MAX);
}

#[test]
fn noise_is_dropped_and_counted_and_the_link_stays_up() {
    run(async {
        let links = links(Duration::from_secs(600), 8);
        let (mut interface, link) = open(&links, 1);
        link.push(&[0x7E, 0x7D, 0x00, 0x7E]).unwrap();
        link.push(&[0x7E, 1, 2, 3, 0x7E]).unwrap();
        let frame = encode_frame(&packet(40));
        for chunk in frame.chunks(7) {
            link.push(chunk).unwrap();
        }
        assert_eq!(next(&mut interface).await, packet(40));
        assert_eq!(interface.stats().bad_frames, 2);
        assert!(!interface.is_closed());
    });
}

#[test]
fn a_chunk_larger_than_gatt_allows_is_refused() {
    run(async {
        let links = links(Duration::from_secs(600), 8);
        let (_interface, link) = open(&links, 1);
        assert_eq!(link.push(&[0; CHUNK_MAX + 1]), Err(IfaceError::TooLarge));
        assert_eq!(link.push(&[0; CHUNK_MAX]), Ok(()));
    });
}

#[test]
fn closing_the_link_closes_the_interface() {
    run(async {
        let links = links(Duration::from_secs(600), 8);
        let (interface, link) = open(&links, 1);
        link.close();
        assert!(interface.is_closed());
        assert_eq!(
            link.push(&encode_frame(&packet(30))),
            Err(IfaceError::Closed)
        );
        assert_eq!(link.pull().await, None);
    });
}

#[test]
fn dropping_the_interface_ends_the_link_once_its_frames_are_pulled() {
    run(async {
        let links = links(Duration::from_secs(600), 8);
        let (interface, link) = open(&links, 1);
        link.set_chunk_size(CHUNK_MAX);
        interface.send(packet(30)).unwrap();
        drop(interface);
        assert_eq!(link.pull().await, Some(encode_frame(&packet(30))));
        assert_eq!(link.pull().await, None);
        assert_eq!(link.push(&[0x7E]), Err(IfaceError::Closed));
    });
}

#[test]
fn a_link_with_no_valid_frame_for_the_idle_time_is_closed() {
    run(async {
        let idle = Duration::from_millis(200);
        let links = links(idle, 8);
        let (mut quiet, _quiet_link) = open(&links, 1);
        let (mut busy, busy_link) = open(&links, 2);
        for _ in 0..6 {
            sleep(idle / 2).await;
            busy_link.push(&encode_frame(&packet(20))).unwrap();
            assert_eq!(next(&mut busy).await, packet(20));
        }
        assert!(quiet.is_closed() && quiet.recv().await.is_none());
        assert!(!busy.is_closed());
    });
}

#[test]
fn at_most_max_links_are_open_and_closing_one_frees_its_place() {
    run(async {
        let links = links(Duration::from_secs(600), 2);
        let (_a, link_a) = open(&links, 1);
        let (_b, _link_b) = open(&links, 2);
        assert!(links.open(InterfaceId::new(3)).is_none());
        link_a.close();
        assert!(links.open(InterfaceId::new(4)).is_some());
    });
}
