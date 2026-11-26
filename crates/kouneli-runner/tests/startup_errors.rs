//! The keys and emission-time errors are ordinary errors: each has a message
//! of its own, and `?` boxes it (`docs/using-kouneli.md`).

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use std::collections::BTreeSet;
use std::error::Error;
use std::io::ErrorKind::{NotFound, PermissionDenied};

use kouneli_runner::emission::EmissionError as E;
use kouneli_runner::keys::{KeysError as K, load_or_create};

/// Each message is new and not the `Debug` form, and `?` boxes each error.
fn check<T: Error + 'static>(errors: impl IntoIterator<Item = T>) {
    let mut messages = BTreeSet::new();
    for error in errors {
        let message = error.to_string();
        assert!(!message.is_empty() && message != format!("{error:?}"));
        assert!(messages.insert(message), "{error:?} repeats a message");
        let boxed = || -> Result<(), Box<dyn Error>> { Err(error)? };
        assert!(boxed().unwrap_err().is::<T>());
    }
}

#[test]
fn startup_errors_are_errors() {
    let mut keys = vec![K::Io(PermissionDenied), K::Io(NotFound), K::Malformed];
    keys.extend([K::Symlink, K::NotAFile, K::NotOwned, K::Exposed]);
    keys.push(K::DirectoryExposed);
    check(keys);
    let mut times = vec![E::Io(PermissionDenied), E::Io(NotFound), E::Malformed];
    times.extend([E::Symlink, E::NotAFile, E::NotOwned, E::Exposed]);
    check(times);
}

/// The usual mistake, a data directory that doesn't exist, mustn't read as
/// a missing keys file, which is simply created.
#[test]
fn a_missing_data_directory_is_named() {
    let dir = std::env::temp_dir().join(format!("kouneli-missing-{}", std::process::id()));
    let error = load_or_create(&dir).unwrap_err();
    assert_eq!(error, K::Io(NotFound));
    assert!(error.to_string().contains("data directory"));
    assert!(error.to_string().contains(&NotFound.to_string()));
}
