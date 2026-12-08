//! The control socket (decision register D11, D36): status, send and
//! subscribe for the node's own user, over a Unix socket in the data
//! directory.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use kouneli_core::{Aspect, Network, Priority};
use kouneli_runner::Node;
use kounelid::cli::{Command, parse};
use kounelid::control::{self, ControlError, SOCKET};
use kounelid::daemon::{RunError, start};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::{sleep, timeout};

struct Data(PathBuf);

impl Data {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kounelid-ctl-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

async fn daemon(data: &Data, flags: &str) -> Node {
    let line = format!("run --data {} {flags}", data.0.display());
    let Ok(Command::Run(config)) = parse(line.split_whitespace().map(str::to_owned)) else {
        panic!("bad flags");
    };
    start(&config).await.unwrap()
}

fn socket(dir: &Path) -> PathBuf {
    dir.join(SOCKET)
}

#[test]
fn the_socket_is_private_to_the_user() {
    run(async {
        let data = Data::new("private");
        let _node = daemon(&data, "").await;
        let path = socket(&data.0);
        let meta = fs::symlink_metadata(&path).unwrap();
        assert!(meta.file_type().is_socket());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let parent = fs::metadata(path.parent().unwrap()).unwrap();
        assert_eq!(parent.permissions().mode() & 0o777, 0o700);
    });
}

#[test]
fn status_names_the_node_and_its_interfaces() {
    run(async {
        let data = Data::new("status");
        let node = daemon(&data, "--listen 127.0.0.1:0").await;
        let status = control::status(&data.0).await.unwrap();
        let identity = format!("{:?}", node.network().local_identity());
        assert!(status.contains(&identity), "{status}");
        assert!(status.contains("listening 127.0.0.1:"), "{status}");
        assert!(status.contains("interfaces 0"), "{status}");
        assert!(status.contains("transport off"), "{status}");
        assert!(status.contains("forwarded_remembered 0"), "{status}");
        assert!(status.contains("relays_waiting 0"), "{status}");
        assert!(status.contains("\ndeliveries_proven 0\n"), "{status}");
        assert!(status.contains("\nkouneli_mode off\n"), "{status}");
        assert!(!status.contains("kouneli_node"), "{status}");
    });
}

#[test]
fn status_says_when_the_node_offers_kouneli_mode_and_names_kouneli_node() {
    run(async {
        let data = Data::new("kouneli-mode");
        let node = daemon(&data, "--kouneli-mode").await;
        let kouneli_node = node.inspect(|engine| engine.kouneli_node()).unwrap();
        let status = control::status(&data.0).await.unwrap();
        assert!(status.contains("\nkouneli_mode groups\n"), "{status}");
        assert!(
            status.contains(&format!("\nkouneli_node {kouneli_node}\n")),
            "{status}"
        );
    });
}

#[test]
fn status_says_when_the_node_relays() {
    run(async {
        let data = Data::new("transport");
        let node = daemon(&data, "--transport --listen 127.0.0.1:0").await;
        assert!(node.is_transport());
        let status = control::status(&data.0).await.unwrap();
        assert!(status.contains("transport on"), "{status}");
    });
}

#[test]
fn send_and_subscribe_carry_a_message_between_daemons() {
    run(async {
        let (data_a, data_b) = (Data::new("a"), Data::new("b"));
        let b = daemon(&data_b, "--listen 127.0.0.1:0").await;
        let addr = b.listening()[0];
        let _a = daemon(&data_a, &format!("--connect {addr}")).await;
        let aspect = Aspect::new("ithrane.zone").unwrap();
        let mut subscription = control::subscribe(&data_b.0, &aspect).await.unwrap();
        let to = subscription.destination();
        let mut sent = Err(ControlError::Refused(String::new()));
        for _ in 0..1_000 {
            sent = control::send(&data_a.0, &to, Priority::Payment, b"hello").await;
            if sent.is_ok() {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        sent.unwrap();
        control::send(&data_a.0, &to, Priority::Bulk, b"again")
            .await
            .unwrap();
        for expected in [
            (Priority::Payment, b"hello".to_vec()),
            (Priority::Bulk, b"again".to_vec()),
        ] {
            let got = timeout(Duration::from_secs(5), subscription.next())
                .await
                .unwrap();
            assert_eq!(got, Some(expected));
        }
    });
}

#[test]
fn a_send_the_node_refuses_reports_why() {
    run(async {
        let data = Data::new("refused");
        let _node = daemon(&data, "").await;
        let nowhere = kouneli_core::Destination::from_bytes([7; 16]);
        let refused = control::send(&data.0, &nowhere, Priority::Bulk, b"m").await;
        assert_eq!(refused, Err(ControlError::Refused("NoPath".into())));
        let big = vec![0; 383];
        let refused = control::send(&data.0, &nowhere, Priority::Bulk, &big).await;
        assert_eq!(
            refused,
            Err(ControlError::Refused("PayloadTooLarge { max: 382 }".into()))
        );
        let huge = vec![0; control::FRAME_MAX];
        let refused = control::send(&data.0, &nowhere, Priority::Bulk, &huge).await;
        assert_eq!(refused, Err(ControlError::TooLarge));
    });
}

#[test]
fn a_stale_socket_is_replaced_and_a_live_one_refuses_a_second_daemon() {
    run(async {
        let data = Data::new("stale");
        let first = daemon(&data, "").await;
        let line = format!("run --data {}", data.0.display());
        let Ok(Command::Run(config)) = parse(line.split_whitespace().map(str::to_owned)) else {
            panic!("bad flags");
        };
        assert!(start(&config).await.is_err(), "a daemon already runs here");
        drop(first);
        sleep(Duration::from_millis(100)).await;
        assert!(!socket(&data.0).exists(), "a clean stop removes the socket");
        // A crashed daemon's socket: bound, then abandoned.
        drop(std::os::unix::net::UnixListener::bind(socket(&data.0)).unwrap());
        assert!(socket(&data.0).exists());
        let second = start(&config).await.unwrap();
        assert!(control::status(&data.0).await.is_ok());
        drop(second);
    });
}

#[test]
fn res_1_an_oversized_frame_or_silence_closes_the_connection() {
    run(async {
        let data = Data::new("frames");
        let _node = daemon(&data, "").await;
        let mut oversized = UnixStream::connect(socket(&data.0)).await.unwrap();
        oversized.write_all(&[0xff, 0xff]).await.unwrap();
        let mut buf = [0_u8; 8];
        let read = timeout(Duration::from_secs(5), oversized.read(&mut buf))
            .await
            .unwrap();
        assert!(matches!(read, Ok(0) | Err(_)), "closed without an answer");
        assert!(
            control::status(&data.0).await.is_ok(),
            "the daemon carries on"
        );
    });
}

#[test]
fn res_1_connections_past_the_limit_are_closed() {
    run(async {
        let data = Data::new("limit");
        let _node = daemon(&data, "").await;
        let mut held = Vec::new();
        for _ in 0..control::CONNECTIONS_MAX {
            held.push(UnixStream::connect(socket(&data.0)).await.unwrap());
        }
        sleep(Duration::from_millis(50)).await;
        assert!(
            control::status(&data.0).await.is_err(),
            "one past the limit"
        );
        drop(held);
        sleep(Duration::from_millis(50)).await;
        assert!(control::status(&data.0).await.is_ok());
    });
}

#[test]
fn the_lock_not_the_socket_keeps_a_second_daemon_out() {
    run(async {
        let data = Data::new("lock");
        let _first = daemon(&data, "").await;
        fs::remove_file(socket(&data.0)).unwrap();
        let line = format!("run --data {}", data.0.display());
        let Ok(Command::Run(config)) = parse(line.split_whitespace().map(str::to_owned)) else {
            panic!("bad flags");
        };
        let second = start(&config).await;
        assert!(
            matches!(&second, Err(RunError::Control(e)) if e.kind() == std::io::ErrorKind::AddrInUse),
            "{second:?}"
        );
    });
}

#[test]
fn a_data_directory_too_long_for_a_socket_is_named() {
    run(async {
        let long = Data::new(&"d".repeat(100));
        let line = format!("run --data {}", long.0.display());
        let Ok(Command::Run(config)) = parse(line.split_whitespace().map(str::to_owned)) else {
            panic!("bad flags");
        };
        let started = start(&config).await;
        let Err(RunError::Control(error)) = started else {
            panic!("{started:?}");
        };
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains("longer than a Unix socket path"));
    });
}

#[test]
fn res_1_a_client_that_says_nothing_is_closed_after_ten_seconds() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("silent");
        let _node = daemon(&data, "").await;
        let mut silent = UnixStream::connect(socket(&data.0)).await.unwrap();
        let mut buf = [0_u8; 1];
        let early = timeout(Duration::from_secs(9), silent.read(&mut buf)).await;
        assert!(early.is_err(), "still open after nine seconds");
        let closed = timeout(Duration::from_secs(2), silent.read(&mut buf)).await;
        assert!(matches!(closed, Ok(Ok(0) | Err(_))), "{closed:?}");
    });
}

#[test]
fn the_size_limits_hold_at_their_edges() {
    run(async {
        let data = Data::new("edges");
        let _node = daemon(&data, "").await;
        let nowhere = kouneli_core::Destination::from_bytes([7; 16]);
        let fits = vec![0; control::FRAME_MAX - 18];
        let refused = control::send(&data.0, &nowhere, Priority::Bulk, &fits).await;
        assert_eq!(
            refused,
            Err(ControlError::Refused("PayloadTooLarge { max: 382 }".into())),
            "the largest frame reaches the node"
        );
        let over = vec![0; control::FRAME_MAX - 17];
        let refused = control::send(&data.0, &nowhere, Priority::Bulk, &over).await;
        assert_eq!(refused, Err(ControlError::TooLarge));
    });
}

/// A data directory whose socket path is exactly `len` bytes.
fn data_with_socket_path(len: usize) -> Data {
    let base = Data::new("x");
    let prefix = base
        .0
        .as_os_str()
        .len()
        .checked_add("/control/socket".len())
        .unwrap();
    drop(base);
    Data::new(&format!(
        "x{}",
        "p".repeat(len.checked_sub(prefix).unwrap())
    ))
}

#[test]
fn a_socket_path_of_103_bytes_works_and_104_does_not() {
    run(async {
        let longest = data_with_socket_path(103);
        assert_eq!(socket(&longest.0).as_os_str().len(), 103);
        let line = format!("run --data {}", longest.0.display());
        let Ok(Command::Run(config)) = parse(line.split_whitespace().map(str::to_owned)) else {
            panic!("bad flags");
        };
        assert!(start(&config).await.is_ok());
        let over = data_with_socket_path(104);
        let line = format!("run --data {}", over.0.display());
        let Ok(Command::Run(config)) = parse(line.split_whitespace().map(str::to_owned)) else {
            panic!("bad flags");
        };
        assert!(matches!(start(&config).await, Err(RunError::Control(_))));
    });
}

#[test]
fn a_control_path_that_is_not_a_directory_stops_the_start() {
    run(async {
        let data = Data::new("notdir");
        fs::write(data.0.join("control"), b"").unwrap();
        let line = format!("run --data {}", data.0.display());
        let Ok(Command::Run(config)) = parse(line.split_whitespace().map(str::to_owned)) else {
            panic!("bad flags");
        };
        let started = start(&config).await;
        assert!(
            matches!(&started, Err(RunError::Control(e)) if e.kind() == std::io::ErrorKind::AlreadyExists),
            "{started:?}"
        );
    });
}
