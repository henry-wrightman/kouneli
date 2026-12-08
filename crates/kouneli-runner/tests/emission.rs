//! The emission-time file (spec §8, invariant ROUTE-2, decision register
//! D58): a running node stores each new emission time there before any
//! frame leaves, a restarted one goes on from it, and a bad file is
//! reported, never replaced.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use kouneli_core::{Aspect, InboundConfig};
use kouneli_node::{EMISSION_RESERVE, IdentityKeys};
use kouneli_runner::emission::{EMISSION_FILE, EmissionError, EmissionStore};
use kouneli_runner::{Node, NodeOptions};

/// A fresh, private directory, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "kounelid-emission-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join(EMISSION_FILE)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Starts a node keeping its times in `dir`, registers an aspect, and
/// returns the time stored once it changes from `before`.
fn stored_after_registering(dir: &Dir, before: Option<String>) -> u64 {
    let store = EmissionStore::open(&dir.0).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let keys = IdentityKeys::generate().unwrap();
            let node = Node::start_with(
                keys,
                InboundConfig::default(),
                NodeOptions::default(),
                store,
            )
            .unwrap();
            node.register(&Aspect::new("ithrane.zone").unwrap());
            let until = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
            loop {
                let now = fs::read_to_string(dir.file()).ok();
                if let Some(text) = now.filter(|text| Some(text) != before.as_ref()) {
                    return text.trim_end().parse().unwrap();
                }
                assert!(Instant::now() < until, "nothing was stored");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
}

#[test]
fn route_2_a_running_node_stores_each_new_time_and_a_restart_reads_it() {
    let dir = Dir::new();
    assert_eq!(EmissionStore::open(&dir.0).unwrap().last(), 0);
    let start = unix_now();
    // The first time comes from the clock, and a reserve ahead is stored.
    let stored = stored_after_registering(&dir, None);
    let first = stored - EMISSION_RESERVE;
    assert!(
        (start..=unix_now()).contains(&first),
        "{first} from the clock"
    );
    let mode = fs::metadata(dir.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");
    assert_eq!(EmissionStore::open(&dir.0).unwrap().last(), stored);
}

#[test]
fn route_2_a_clock_behind_the_file_counts_on_from_it() {
    let dir = Dir::new();
    let ahead = unix_now() + 100_000;
    fs::write(dir.file(), format!("{ahead}\n")).unwrap();
    let next = stored_after_registering(&dir, Some(format!("{ahead}\n")));
    assert_eq!(next, ahead + 1 + EMISSION_RESERVE);
}

#[test]
fn a_bad_file_is_reported_not_replaced() {
    let longest = "9".repeat(31);
    let too_long = format!("{}\n", "0".repeat(32));
    for text in [
        "",
        "\n",
        "12x\n",
        "-1\n",
        "+5\n",
        "1 2\n",
        "1099511627776\n",
        &longest,
        &too_long,
    ] {
        let dir = Dir::new();
        fs::write(dir.file(), text).unwrap();
        let opened = EmissionStore::open(&dir.0);
        assert_eq!(opened.err(), Some(EmissionError::Malformed), "{text:?}");
        assert_eq!(fs::read_to_string(dir.file()).unwrap(), text);
    }
    // The largest time 5 bytes hold is a time.
    let dir = Dir::new();
    fs::write(dir.file(), "1099511627775\n").unwrap();
    assert_eq!(EmissionStore::open(&dir.0).unwrap().last(), (1 << 40) - 1);
    let dir = Dir::new();
    symlink("/dev/null", dir.file()).unwrap();
    assert_eq!(
        EmissionStore::open(&dir.0).err(),
        Some(EmissionError::Symlink)
    );
    let dir = Dir::new();
    fs::create_dir(dir.file()).unwrap();
    assert_eq!(
        EmissionStore::open(&dir.0).err(),
        Some(EmissionError::NotAFile)
    );
}

#[test]
fn a_padded_file_is_read_and_an_exposed_or_hidden_one_is_reported() {
    // Leading zeros, in the longest file read.
    let dir = Dir::new();
    let padded = format!("{:0>31}\n", 1_794_928_956);
    assert_eq!(padded.len(), 32);
    fs::write(dir.file(), &padded).unwrap();
    assert_eq!(EmissionStore::open(&dir.0).unwrap().last(), 1_794_928_956);
    // One that others could write is refused.
    let dir = Dir::new();
    fs::write(dir.file(), "5\n").unwrap();
    fs::set_permissions(dir.file(), fs::Permissions::from_mode(0o662)).unwrap();
    assert_eq!(
        EmissionStore::open(&dir.0).err(),
        Some(EmissionError::Exposed)
    );
    fs::set_permissions(dir.file(), fs::Permissions::from_mode(0o620)).unwrap();
    assert_eq!(
        EmissionStore::open(&dir.0).err(),
        Some(EmissionError::Exposed)
    );
    fs::set_permissions(dir.file(), fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(EmissionStore::open(&dir.0).unwrap().last(), 5);
    // A file that can't be looked up isn't taken as missing.
    let dir = Dir::new();
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o600)).unwrap();
    let opened = EmissionStore::open(&dir.0);
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        opened.err(),
        Some(EmissionError::Io(std::io::ErrorKind::PermissionDenied))
    );
}
