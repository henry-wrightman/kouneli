//! `kounelid run` end to end (decision register D34): two daemons set up from
//! command lines, one listening and one dialling, with keys kept on disk.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use kouneli_core::{Aspect, Network, Priority, SendError};
use kouneli_iface::kiss::KissConfigError;
use kouneli_iface::rnode::ConfigError;
use kouneli_iface::{Interface, InterfaceKind};
use kouneli_runner::KissOpenError;
use kouneli_runner::keys::KeysError;
use kounelid::cli::{Command, parse};
use kounelid::daemon::{RunError, start};
use tokio::time::{sleep, timeout};

/// A fresh, private data directory, removed when dropped.
struct Data(PathBuf);

impl Data {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("kounelid-daemon-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn arg(&self) -> String {
        self.0.display().to_string()
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(line: &str) -> kounelid::cli::RunConfig {
    match parse(line.split_whitespace().map(str::to_owned)) {
        Ok(Command::Run(config)) => config,
        other => panic!("{other:?}"),
    }
}

#[test]
fn two_daemons_talk_and_keep_their_identities() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (data_a, data_b) = (Data::new("a"), Data::new("b"));
        let b = start(&config(&format!(
            "run --data {} --listen 127.0.0.1:0 --aspect ithrane.zone",
            data_b.arg()
        )))
        .await
        .unwrap();
        let port = b.listening()[0];
        let a = start(&config(&format!(
            "run --data {} --connect {port}",
            data_a.arg()
        )))
        .await
        .unwrap();
        let aspect = Aspect::new("ithrane.zone").unwrap();
        let (to_b, at_b) = (b.register(&aspect), b.network().subscribe(&aspect));
        let mut sent = Err(SendError::NoPath);
        for _ in 0..1_000 {
            sent = a
                .network()
                .send(&to_b, Priority::Bulk, Bytes::from_static(b"hello"))
                .await;
            if !matches!(sent, Err(SendError::NoPath)) {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        sent.unwrap();
        let got = timeout(Duration::from_secs(5), at_b.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.payload, Bytes::from_static(b"hello"));
        let identity = a.network().local_identity();
        drop(a);
        gone(&data_a.0.join(kounelid::control::SOCKET)).await;
        let again = start(&config(&format!("run --data {}", data_a.arg())))
            .await
            .unwrap();
        assert_eq!(again.network().local_identity(), identity);
    });
}

#[test]
fn a_daemon_with_an_exposed_data_directory_refuses_to_start() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("exposed");
        fs::set_permissions(&data.0, fs::Permissions::from_mode(0o777)).unwrap();
        let started = start(&config(&format!("run --data {}", data.arg()))).await;
        assert!(matches!(
            started,
            Err(RunError::Keys(KeysError::DirectoryExposed))
        ));
        fs::set_permissions(&data.0, fs::Permissions::from_mode(0o700)).unwrap();
    });
}

#[test]
fn many_interfaces_at_start_all_open() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("many");
        let mut line = format!("run --data {}", data.arg());
        for _ in 0..20 {
            line.push_str(" --udp 127.0.0.1:0,127.0.0.1:9");
        }
        let node = start(&config(&line)).await.unwrap();
        for _ in 0..500 {
            if node.interfaces() == 20 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!((node.interfaces(), node.interfaces_refused()), (20, 0));
    });
}

#[test]
fn interfaces_sets_how_many_the_node_tracks() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("table");
        let line = format!(
            "run --data {} --interfaces 1 --udp 127.0.0.1:0,127.0.0.1:9",
            data.arg()
        );
        let node = start(&config(&line)).await.unwrap();
        let id = node.interface_id();
        let (extra, _uplink, _outgoing) = Interface::driven(id, InterfaceKind::Tcp);
        node.add_interface(extra).unwrap();
        for _ in 0..500 {
            if node.interfaces_refused() == 1 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!((node.interfaces(), node.interfaces_refused()), (1, 1));
    });
}

#[test]
fn listener_limits_reach_the_listener() {
    use tokio::io::AsyncReadExt;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("limits");
        let line = format!(
            "run --data {} --listen 127.0.0.1:0 --listen-connections 1",
            data.arg()
        );
        let node = start(&config(&line)).await.unwrap();
        let addr = node.listening()[0];
        let _first = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut second = tokio::net::TcpStream::connect(addr).await.unwrap();
        let read = timeout(Duration::from_secs(5), second.read(&mut [0; 1])).await;
        assert!(
            matches!(read, Ok(Ok(0))),
            "the one past the limit is closed"
        );
    });
}

/// Waits until the stopped daemon's tasks have removed `socket`.
async fn gone(socket: &std::path::Path) {
    for _ in 0..500 {
        if !socket.exists() {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("the stopped daemon kept its socket");
}

#[test]
fn an_rnode_that_isnt_plugged_in_doesnt_stop_the_daemon() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("rnode");
        let port = data.0.join("no-such-port");
        let node = start(&config(&format!(
            "run --data {} --rnode {} --region eu868 --frequency 868100000 \
             --bandwidth 125000 --spreading-factor 7 --coding-rate 5 --tx-power 14",
            data.arg(),
            port.display()
        )))
        .await
        .unwrap();
        // It keeps trying to open the port, and the node runs meanwhile.
        sleep(Duration::from_millis(300)).await;
        assert!(!node.is_stopped());
        assert_eq!(node.interfaces(), 0);
        node.shutdown();
    });
}

/// Starts the daemon with RNode settings `edit` changes, built by hand
/// because the flags would refuse them while parsing, and returns why it
/// refused. Nothing is set up first: not even the keys file.
fn refused_rnode(
    name: &str,
    edit: impl FnOnce(&mut kouneli_iface::rnode::RnodeConfig),
) -> RunError {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new(name);
        let mut run = config(&format!("run --data {}", data.arg()));
        let mut settings = config(
            "run --data d --rnode p --region us915 --frequency 915000000 --bandwidth 500000 \
             --spreading-factor 7 --coding-rate 5 --tx-power 14",
        )
        .rnode
        .unwrap()
        .1;
        edit(&mut settings);
        run.rnode = Some(Box::new((data.0.join("port"), settings)));
        let refused = start(&run).await.err().unwrap();
        assert_eq!(fs::read_dir(&data.0).unwrap().count(), 0, "{refused}");
        refused
    })
}

#[test]
fn radio_1_refused_rnode_settings_stop_the_daemon_before_it_starts() {
    let refused = refused_rnode("rnode-refused", |settings| {
        settings.channel.bandwidth = kouneli_iface::radio::Bandwidth::Khz125;
    });
    assert!(matches!(refused, RunError::Radio(_)), "{refused}");
    assert!(refused.to_string().starts_with("RNode: "));
}

#[test]
fn an_amateur_rnode_without_a_callsign_stops_the_daemon_before_it_starts() {
    // Spec §7: amateur use needs the operator's callsign (D110).
    let refused = refused_rnode("rnode-amateur", |settings| {
        settings.region = kouneli_iface::radio::Region::Amateur;
    });
    assert!(
        matches!(refused, RunError::Radio(ConfigError::Amateur)),
        "{refused}"
    );
    assert!(refused.to_string().contains("callsign"));
}

#[test]
fn a_daemon_with_amateur_radios_runs_until_stopped() {
    // With the callsign, amateur radios are taken (D111). Neither port
    // opens, so nothing is owed and the daemon stops at once.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("amateur");
        let run = config(&format!(
            "run --data {0} --rnode {0}/rnode --region amateur --frequency 433500000 \
             --bandwidth 125000 --spreading-factor 7 --coding-rate 5 --tx-power 10 \
             --kiss-tcp 127.0.0.1:1 --kiss-region amateur --kiss-frequency 144800000 \
             --kiss-width 12500 --kiss-bit-rate 1200 --kiss-tx-power 10 \
             --kiss-max-frame 500 --callsign M0ABC --identify-every 5",
            data.arg()
        ));
        let stopping = sleep(Duration::from_millis(300));
        timeout(
            Duration::from_secs(10),
            kounelid::daemon::run(run, stopping),
        )
        .await
        .unwrap()
        .unwrap();
    });
}

/// Starts the daemon with KISS settings `edit` changes, built by hand
/// because the flags would refuse them while parsing, and returns why it
/// refused. Nothing is set up first: not even the keys file (D104).
fn refused_kiss(name: &str, edit: impl FnOnce(&mut kouneli_iface::kiss::KissConfig)) -> RunError {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new(name);
        let mut run = config(&format!("run --data {}", data.arg()));
        let mut kiss = config(
            "run --data d --kiss-tcp 127.0.0.1:8001 --kiss-region eu868 \
             --kiss-frequency 869525000 --kiss-width 25000 --kiss-bit-rate 9600 \
             --kiss-tx-power 14 --kiss-max-frame 500",
        )
        .kiss
        .unwrap();
        edit(&mut kiss.1);
        run.kiss = Some(kiss);
        let refused = start(&run).await.err().unwrap();
        assert_eq!(fs::read_dir(&data.0).unwrap().count(), 0, "{refused}");
        refused
    })
}

#[test]
fn kiss_settings_the_region_refuses_stop_the_daemon_before_it_starts() {
    let amateur = refused_kiss("kiss-amateur", |settings| {
        settings.region = kouneli_iface::radio::Region::Amateur;
    });
    assert!(
        matches!(
            amateur,
            RunError::Kiss(KissOpenError::Refused(KissConfigError::Amateur))
        ),
        "{amateur}"
    );
    let slow = refused_kiss("kiss-slow", |settings| {
        settings.tnc.persistence = 0;
        settings.tnc.slot_time = Duration::from_millis(40);
    });
    assert!(matches!(slow, RunError::Kiss(_)), "{slow}");
    assert!(slow.to_string().starts_with("KISS: "));
}

#[test]
fn a_kiss_tnc_the_flags_name_is_opened() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = Data::new("kiss-open");
        let tnc = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        tnc.set_nonblocking(true).unwrap();
        let addr = tnc.local_addr().unwrap();
        let node = start(&config(&format!(
            "run --data {} --kiss-tcp {addr} --kiss-region eu868 --kiss-frequency 869525000 \
             --kiss-width 25000 --kiss-bit-rate 9600 --kiss-tx-power 14 --kiss-max-frame 500",
            data.arg()
        )))
        .await
        .unwrap();
        // Accepted once and kept, so the driver doesn't see a hangup.
        let connected = timeout(Duration::from_secs(5), async {
            loop {
                if let Ok((stream, _)) = tnc.accept() {
                    break stream;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        let _tnc_side = connected.expect("the TNC wasn't opened");
        let up = timeout(Duration::from_secs(5), async {
            while node.interfaces() == 0 {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(up.is_ok(), "no interface for the TNC");
        node.shutdown();
    });
}
