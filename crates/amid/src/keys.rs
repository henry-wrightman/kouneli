//! The keys file (spec §5, decision register D10, D34): the node's identity,
//! kept on the device and readable only by its user.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use ami_node::{IdentityKeys, SECRET_KEY_LEN};

/// The keys file's name in the data directory.
pub const KEYS_FILE: &str = "keys";

/// Permission bits for anyone but the owner: group and others.
const OTHERS: u32 = 0o077;
/// Write permission for group and others.
const OTHERS_WRITE: u32 = 0o022;

/// Why the keys couldn't be loaded or created.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeysError {
    /// Reading or writing failed, or there was no randomness.
    Io(io::ErrorKind),
    /// The keys file is a symlink.
    Symlink,
    /// The keys file belongs to another user.
    NotOwned,
    /// Someone else can read or write the keys file.
    Exposed,
    /// Someone else can write to the data directory, so could replace the
    /// keys.
    DirectoryExposed,
    /// The keys file isn't 64 bytes.
    Malformed,
}

impl From<io::Error> for KeysError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// The identity in `dir`'s keys file, created there on first use.
///
/// # Errors
///
/// A [`KeysError`] if the directory or the file is exposed, the file is a
/// symlink or another user's, or it can't be read or written. A file of the
/// wrong size is reported, never replaced.
pub fn load_or_create(dir: &Path) -> Result<IdentityKeys, KeysError> {
    let user = current_user(dir)?;
    let mode = fs::metadata(dir)?.mode();
    if mode & OTHERS_WRITE != 0 {
        return Err(KeysError::DirectoryExposed);
    }
    let path = dir.join(KEYS_FILE);
    match fs::symlink_metadata(&path) {
        Ok(meta) => load(&path, &meta, user),
        Err(error) if error.kind() == io::ErrorKind::NotFound => create(&path),
        Err(error) => Err(error.into()),
    }
}

fn load(path: &Path, meta: &fs::Metadata, user: u32) -> Result<IdentityKeys, KeysError> {
    if meta.file_type().is_symlink() {
        return Err(KeysError::Symlink);
    }
    if meta.uid() != user {
        return Err(KeysError::NotOwned);
    }
    if meta.mode() & OTHERS != 0 {
        return Err(KeysError::Exposed);
    }
    let mut bytes = ami_node::Zeroizing::new([0_u8; SECRET_KEY_LEN]);
    let mut file = File::open(path)?;
    let mut extra = [0_u8; 1];
    let complete = file.read_exact(bytes.as_mut()).is_ok() && file.read(&mut extra)? == 0;
    if !complete {
        return Err(KeysError::Malformed);
    }
    Ok(IdentityKeys::from_secret_bytes(&bytes))
}

fn create(path: &Path) -> Result<IdentityKeys, KeysError> {
    let keys = IdentityKeys::generate().map_err(|_| KeysError::Io(io::ErrorKind::Other))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(keys.to_secret_bytes().as_ref())?;
    file.sync_all()?;
    Ok(keys)
}

/// The current user: the owner of a file this process creates in `dir`,
/// removed at once. This needs no `libc`.
fn current_user(dir: &Path) -> Result<u32, KeysError> {
    let probe = dir.join(format!(".keys-probe-{}", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&probe)?;
    let user = file.metadata().map(|meta| meta.uid());
    fs::remove_file(&probe)?;
    Ok(user?)
}
