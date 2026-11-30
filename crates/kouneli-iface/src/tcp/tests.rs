//! An evicted connection's tasks stop, so its socket closes (D122).

use std::time::Duration;

use kouneli_types::InterfaceId;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use super::slots::Slots;
use super::{TcpConfig, start};

#[test]
fn an_evicted_connection_is_closed() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let slots = Slots::new(2, 4, 8);
        let mut clients = Vec::new();
        let mut interfaces = Vec::new();
        for (n, address) in ["10.0.0.1", "10.0.0.2"].into_iter().enumerate() {
            clients.push(TcpStream::connect(addr).await.unwrap());
            let (server, _) = listener.accept().await.unwrap();
            let slot = slots.reserve(address.parse().unwrap());
            let id = InterfaceId::new(u32::try_from(n).unwrap());
            interfaces.push(start(id, server, &TcpConfig::default(), None, slot));
        }
        let _newcomer = slots.reserve("10.1.0.1".parse().unwrap()).unwrap();
        let wait = Duration::from_secs(5);
        let mut byte = [0_u8; 1];
        let read = timeout(wait, clients[1].read(&mut byte)).await;
        assert_eq!(read.unwrap().unwrap(), 0, "the newest is closed");
        let read = timeout(Duration::from_millis(100), clients[0].read(&mut byte)).await;
        assert!(read.is_err(), "the other stays open");
        assert!(timeout(wait, interfaces[1].recv()).await.unwrap().is_none());
        assert!(!interfaces[0].is_closed(), "its interface lives");
    });
}

#[test]
fn tasks_handed_over_after_an_eviction_are_stopped() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let slots = Slots::new(2, 4, 8);
        let evicted = ["10.0.0.1", "10.0.0.2"].map(|a| slots.reserve(a.parse().unwrap()));
        let _newcomer = slots.reserve("10.1.0.1".parse().unwrap()).unwrap();
        let tasks = [(); 2].map(|()| tokio::spawn(std::future::pending::<()>()));
        let closer = evicted[1].as_ref().unwrap().closer();
        closer.hold(tasks.each_ref().map(tokio::task::JoinHandle::abort_handle));
        for task in tasks {
            assert!(
                timeout(Duration::from_secs(5), task)
                    .await
                    .unwrap()
                    .is_err()
            );
        }
    });
}
