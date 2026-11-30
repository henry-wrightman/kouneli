//! The listeners' peer list and kept slots as flags (ADR 0017 decisions 3
//! and 6, D129).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use kouneli_iface::PeerListError;

use super::{KEPT, PEERS, PEERS_FILE_MAX};
use crate::cli::{ArgsError, Command, RunConfig, parse};

/// A file holding `bytes`, removed when dropped.
struct File(PathBuf);

impl File {
    fn new(bytes: &[u8]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("kounelid-peers-{}-{n}", std::process::id()));
        fs::write(&path, bytes).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// `run` with one listener and `extra`.
fn run(extra: &str) -> Result<Command, ArgsError> {
    let line = format!("run --data d --listen 0.0.0.0:4242 {extra}");
    parse(line.split_whitespace().map(str::to_owned))
}

fn config(extra: &str) -> RunConfig {
    match run(extra) {
        Ok(Command::Run(config)) => config,
        other => panic!("{extra}: {other:?}"),
    }
}

#[test]
fn the_peer_list_and_kept_slots_reach_the_listeners() {
    let file = File::new(b"# validators\n10.0.0.0/8\n2001:db8::/32\n");
    let listen = config(&format!("--listen-kept 4 --listen-peers {}", file.path())).listen_config;
    assert_eq!((listen.peers.len(), listen.kept_slots), (2, 4));
    assert!(listen.peers.contains("10.1.2.3".parse().unwrap()));
    // A list alone keeps no slot (its peers are still never evicted).
    let listen = config(&format!("--listen-peers {}", file.path())).listen_config;
    assert_eq!((listen.peers.len(), listen.kept_slots), (2, 0));
    assert!(config("").listen_config.peers.is_empty());
}

#[test]
fn kept_slots_need_a_list_and_fit_the_connections() {
    let file = File::new(b"10.0.0.0/8");
    let peers = format!("--listen-peers {}", file.path());
    assert_eq!(run("--listen-kept 2"), Err(ArgsError::Needs(KEPT, PEERS)));
    for good in ["1", "16"] {
        assert!(
            run(&format!("{peers} --listen-kept {good}")).is_ok(),
            "{good}"
        );
    }
    let all = config(&format!("{peers} --listen-kept 4 --listen-connections 4"));
    assert_eq!(
        all.listen_config.kept_slots, 4,
        "a listener for listed peers only"
    );
    let cases = [
        ("", "17"),
        ("--listen-connections 4", "5"),
        ("", "0"),
        ("", "x"),
    ];
    for (extra, bad) in cases {
        let refused = ArgsError::Invalid(KEPT, bad.to_owned());
        assert_eq!(
            run(&format!("{peers} {extra} --listen-kept {bad}")),
            Err(refused)
        );
    }
    let twice = format!("{peers} --listen-kept 1 --listen-kept 2");
    assert_eq!(run(&twice), Err(ArgsError::Repeated(KEPT)));
}

#[test]
fn the_peer_list_needs_a_listener_and_is_given_once() {
    let file = File::new(b"10.0.0.0/8");
    let line = format!("run --data d --listen-peers {}", file.path());
    let refused = ArgsError::Needs(PEERS, "--listen");
    assert_eq!(
        parse(line.split_whitespace().map(str::to_owned)),
        Err(refused)
    );
    let twice = format!("--listen-peers {0} --listen-peers {0}", file.path());
    assert_eq!(run(&twice), Err(ArgsError::Repeated(PEERS)));
    let then_missing = format!("--listen-peers {} --listen-peers /nowhere", file.path());
    assert_eq!(
        run(&then_missing),
        Err(ArgsError::Repeated(PEERS)),
        "before reading"
    );
}

#[test]
fn a_bad_peer_list_is_refused_before_anything_starts() {
    let typo = File::new(b"10.0.0.0/8\n10.0.0.1/8\n");
    let refused = ArgsError::PeerList(PeerListError::HostBits { line: 2 });
    assert_eq!(
        run(&format!("--listen-peers {}", typo.path())),
        Err(refused)
    );
    let empty = File::new(b"# nobody yet\n");
    let not_utf8 = File::new(&[0xff, b'\n']);
    let huge = File::new(&vec![b'#'; PEERS_FILE_MAX + 1]);
    let missing = File::new(b"10.0.0.0/8");
    let missing_path = missing.path().to_owned();
    drop(missing);
    let directory = std::env::temp_dir();
    let directory = directory.to_str().unwrap();
    let paths = [
        empty.path(),
        not_utf8.path(),
        huge.path(),
        &missing_path,
        directory,
    ];
    for path in paths {
        let refused = ArgsError::Invalid(PEERS, path.to_owned());
        assert_eq!(run(&format!("--listen-peers {path}")), Err(refused));
    }
    let mut fits = b"10.0.0.0/8\n".to_vec();
    fits.resize(PEERS_FILE_MAX, b'#');
    let fits = File::new(&fits);
    assert!(run(&format!("--listen-peers {}", fits.path())).is_ok());
}

#[test]
fn a_bad_peer_list_says_where() {
    let error = ArgsError::PeerList(PeerListError::Malformed { line: 3 });
    assert_eq!(
        error.to_string(),
        "--listen-peers: line 3: not an address or a block"
    );
}
