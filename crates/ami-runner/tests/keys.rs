//! The keys file (spec §5, decision register D10, D34): created once with
//! mode 0600, loaded only when nobody else can read or replace it.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ami_runner::keys::{KEYS_FILE, KeysError, load_or_create};

/// A fresh, private directory, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "amid-keys-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }

    fn keys(&self) -> PathBuf {
        self.0.join(KEYS_FILE)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_first_start_creates_private_keys_and_later_starts_load_them() {
    let dir = Dir::new();
    let created = load_or_create(&dir.0).unwrap();
    assert_eq!(mode(&dir.keys()), 0o600);
    assert_eq!(fs::read(dir.keys()).unwrap().len(), 64);
    let loaded = load_or_create(&dir.0).unwrap();
    assert_eq!(loaded.public(), created.public());
    let entries = fs::read_dir(&dir.0).unwrap().count();
    assert_eq!(entries, 1, "no probe file is left behind");
}

#[test]
fn keys_anyone_else_can_read_or_write_are_refused() {
    for exposed in [0o640, 0o604, 0o620, 0o602] {
        let dir = Dir::new();
        load_or_create(&dir.0).unwrap();
        fs::set_permissions(dir.keys(), fs::Permissions::from_mode(exposed)).unwrap();
        assert_eq!(
            load_or_create(&dir.0).err(),
            Some(KeysError::Exposed),
            "{exposed:o}"
        );
    }
}

#[test]
fn a_directory_anyone_else_can_write_is_refused() {
    for exposed in [0o720, 0o702] {
        let dir = Dir::new();
        load_or_create(&dir.0).unwrap();
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(exposed)).unwrap();
        assert_eq!(
            load_or_create(&dir.0).err(),
            Some(KeysError::DirectoryExposed)
        );
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let dir = Dir::new();
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o722)).unwrap();
    assert_eq!(
        load_or_create(&dir.0).err(),
        Some(KeysError::DirectoryExposed)
    );
    assert!(!dir.keys().exists(), "nothing is created there either");
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_symlink_in_place_of_the_keys_is_refused() {
    let (dir, elsewhere) = (Dir::new(), Dir::new());
    load_or_create(&elsewhere.0).unwrap();
    symlink(elsewhere.keys(), dir.keys()).unwrap();
    assert_eq!(load_or_create(&dir.0).err(), Some(KeysError::Symlink));
}

#[test]
fn a_keys_file_of_the_wrong_size_is_refused_not_replaced() {
    for len in [0, 63, 65] {
        let dir = Dir::new();
        load_or_create(&dir.0).unwrap();
        fs::write(dir.keys(), vec![1; len]).unwrap();
        assert_eq!(load_or_create(&dir.0).err(), Some(KeysError::Malformed));
        assert_eq!(fs::read(dir.keys()).unwrap().len(), len);
    }
}

#[test]
fn a_missing_directory_is_an_error() {
    let dir = Dir::new();
    let missing = dir.0.join("nowhere");
    assert!(matches!(load_or_create(&missing), Err(KeysError::Io(_))));
}

#[test]
fn a_pending_file_left_by_a_crash_is_replaced() {
    let dir = Dir::new();
    fs::write(dir.0.join("keys.new"), b"half").unwrap();
    let created = load_or_create(&dir.0).unwrap();
    assert!(!dir.0.join("keys.new").exists());
    assert_eq!(load_or_create(&dir.0).unwrap().public(), created.public());
}

#[test]
fn a_fifo_in_place_of_the_keys_is_refused_without_waiting() {
    let dir = Dir::new();
    let made = std::process::Command::new("mkfifo")
        .arg(dir.keys())
        .status()
        .unwrap();
    assert!(made.success());
    assert_eq!(load_or_create(&dir.0).err(), Some(KeysError::NotAFile));
}

#[test]
fn keys_load_from_a_read_only_directory() {
    let dir = Dir::new();
    let created = load_or_create(&dir.0).unwrap();
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500)).unwrap();
    let loaded = load_or_create(&dir.0);
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(loaded.unwrap().public(), created.public());
}
