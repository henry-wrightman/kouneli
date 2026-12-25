//! How fast one transfer goes between two nodes over TCP (ADR 0020): on the
//! loopback address, and through a proxy that adds 50 ms each way, for 1 MiB
//! and for 4 MiB, which outlasts a few seconds of the inbound budgets. Run
//! by hand with `--ignored --nocapture`; it prints the speeds.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod support;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use bytes::Bytes;
use kouneli_core::{
    Aspect, Delivery, Destination, InboundConfig, Network, Priority, SendError, Urgency,
};
use kouneli_iface::{TcpConfig, connect_tcp, listen_tcp};
use kouneli_runner::NodeOptions;
use support::TestNode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{sleep, sleep_until, timeout};

const MIB: usize = 1 << 20;

fn node() -> TestNode {
    support::start_with(InboundConfig::default(), NodeOptions::default())
}

fn aspect() -> Aspect {
    Aspect::new("ithrane.zone").unwrap()
}

/// Copies `from` to `to`, each read `delay` later.
async fn delay_copy<R, W>(mut from: R, mut to: W, delay: Duration)
where
    R: AsyncReadExt + Unpin + Send + 'static,
    W: AsyncWriteExt + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::channel::<(tokio::time::Instant, Vec<u8>)>(4_096);
    tokio::spawn(async move {
        let mut buf = vec![0; 65_536];
        while let Ok(n) = from.read(&mut buf).await {
            if n == 0
                || tx
                    .send((
                        tokio::time::Instant::now().checked_add(delay).unwrap(),
                        buf[..n].to_vec(),
                    ))
                    .await
                    .is_err()
            {
                return;
            }
        }
    });
    while let Some((at, bytes)) = rx.recv().await {
        sleep_until(at).await;
        if to.write_all(&bytes).await.is_err() {
            return;
        }
    }
}

/// A proxy to `to` that adds `delay` each way, for one connection.
async fn delaying_proxy(to: SocketAddr, delay: Duration) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (near, _) = listener.accept().await.unwrap();
        let far = TcpStream::connect(to).await.unwrap();
        near.set_nodelay(true).unwrap();
        far.set_nodelay(true).unwrap();
        let (near_read, near_write) = near.into_split();
        let (far_read, far_write) = far.into_split();
        tokio::spawn(delay_copy(near_read, far_write, delay));
        delay_copy(far_read, near_write, delay).await;
    });
    addr
}

/// Sends until `to` has a path, for at most ten seconds.
async fn send_when_reachable(from: &TestNode, to: &Destination) {
    for _ in 0..1_000 {
        match from
            .network()
            .send(to, Priority::Consensus, Bytes::from_static(b"hello"))
            .await
        {
            Err(SendError::NoPath) => sleep(Duration::from_millis(10)).await,
            result => {
                result.unwrap();
                return;
            }
        }
    }
    panic!("no path within ten seconds");
}

/// KiB a second for one transfer of `size` bytes from one node to another,
/// with `delay` added each way.
async fn speed(size: usize, delay: Duration) -> f64 {
    let (a, b) = (node(), node());
    let acceptor = listen_tcp("127.0.0.1:0".parse().unwrap(), TcpConfig::default())
        .await
        .unwrap();
    let mut addr = acceptor.local_addr().unwrap();
    if !delay.is_zero() {
        addr = delaying_proxy(addr, delay).await;
    }
    let b_id = b.interface_id();
    let accepting = tokio::spawn(async move { acceptor.accept(b_id).await });
    let on_a = connect_tcp(a.interface_id(), addr, TcpConfig::default())
        .await
        .unwrap();
    a.add_interface(on_a).unwrap();
    b.add_interface(accepting.await.unwrap().unwrap()).unwrap();
    let to_b = b.register(&aspect());
    let at_b = b.network().subscribe(&aspect());
    send_when_reachable(&a, &to_b).await;
    let payload = Bytes::from(
        (0..size)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect::<Vec<u8>>(),
    );
    let start = Instant::now();
    let receipt = a
        .network()
        .send_transfer(&to_b, Priority::Sync, payload.clone(), Urgency::Normal)
        .await
        .unwrap();
    let got = timeout(Duration::from_secs(180), async {
        loop {
            let message = at_b.recv().await.unwrap();
            if message.payload.len() == size {
                return message;
            }
        }
    })
    .await
    .expect("the transfer took over three minutes");
    let took = start.elapsed();
    assert_eq!(got.payload, payload);
    assert_eq!(receipt.delivered().await, Delivery::Delivered);
    f64::from(u32::try_from(size).unwrap()) / 1_024.0 / took.as_secs_f64()
}

#[test]
#[ignore = "measures speed, for up to a minute; prints it"]
fn one_transfer_on_loopback_and_at_a_100_ms_round_trip() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for size in [MIB, 4 * MIB] {
        let loopback = runtime.block_on(speed(size, Duration::ZERO));
        let delayed = runtime.block_on(speed(size, Duration::from_millis(50)));
        let mib = size / MIB;
        println!(
            "transfer speed, {mib} MiB: {loopback:.0} KiB/s on loopback, {delayed:.0} KiB/s at 100 ms"
        );
    }
}
