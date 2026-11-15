//! The keys file (spec §5, decision register D10, D34): the node's identity,
//! kept on the device and readable only by its user.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use ami_node::{IdentityKeys, SECRET_KEY_LEN, Zeroizing};

/// The keys file's name in the data directory.
pub const KEYS_FILE: &str = "keys";

/// Where a new keys file is written before it is linked into place.
const PENDING_FILE: &str = "keys.new";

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
    /// The keys file isn't a regular file, or changed while it was opened.
    NotAFile,
    /// The keys file or the data directory belongs to another user, who
    /// could replace the keys.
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
/// A [`KeysError`] if the directory or the file is exposed or another
/// user's, the file is a symlink or not a regular file, or it can't be read
/// or written. A file of the wrong size is reported, never replaced.
pub fn load_or_create(dir: &Path) -> Result<IdentityKeys, KeysError> {
    let user = current_user()?;
    let meta = fs::metadata(dir)?;
    if meta.uid() != user {
        return Err(KeysError::NotOwned);
    }
    if meta.mode() & OTHERS_WRITE != 0 {
        return Err(KeysError::DirectoryExposed);
    }
    let path = dir.join(KEYS_FILE);
    match fs::symlink_metadata(&path) {
        Ok(meta) => load(&path, &meta, user),
        Err(error) if error.kind() == io::ErrorKind::NotFound => create(dir),
        Err(error) => Err(error.into()),
    }
}

fn load(path: &Path, meta: &fs::Metadata, user: u32) -> Result<IdentityKeys, KeysError> {
    if meta.file_type().is_symlink() {
        return Err(KeysError::Symlink);
    }
    // Checked before opening, which would wait for ever on a FIFO.
    if !meta.is_file() {
        return Err(KeysError::NotAFile);
    }
    if meta.uid() != user {
        return Err(KeysError::NotOwned);
    }
    if meta.mode() & OTHERS != 0 {
        return Err(KeysError::Exposed);
    }
    let mut file = File::open(path)?;
    let opened = file.metadata()?;
    if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
        return Err(KeysError::NotAFile);
    }
    let mut bytes = Zeroizing::new([0_u8; SECRET_KEY_LEN]);
    match file.read_exact(bytes.as_mut()) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Err(KeysError::Malformed);
        }
        Err(error) => return Err(error.into()),
    }
    if file.read(&mut [0_u8; 1])? != 0 {
        return Err(KeysError::Malformed);
    }
    Ok(IdentityKeys::from_secret_bytes(&bytes))
}

/// Writes new keys to a pending file, then links it into place, so a crash
/// never leaves a short keys file. Another process that got there first
/// wins, and its keys are loaded.
fn create(dir: &Path) -> Result<IdentityKeys, KeysError> {
    let keys = IdentityKeys::generate().map_err(|_| KeysError::Io(io::ErrorKind::Other))?;
    let pending = dir.join(PENDING_FILE);
    match fs::remove_file(&pending) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&pending)?;
    file.write_all(keys.to_secret_bytes().as_ref())?;
    file.sync_all()?;
    let linked = fs::hard_link(&pending, dir.join(KEYS_FILE));
    fs::remove_file(&pending)?;
    File::open(dir)?.sync_all()?;
    match linked {
        Ok(()) => Ok(keys),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => load_or_create(dir),
        Err(error) => Err(error.into()),
    }
}

/// The current user, with no `libc`: the owner of `/proc/self` where there
/// is one, as on Linux; otherwise the owner of a probe file created and
/// removed in the temporary directory.
fn current_user() -> Result<u32, KeysError> {
    if let Ok(meta) = fs::metadata("/proc/self") {
        return Ok(meta.uid());
    }
    let temp = std::env::temp_dir();
    for attempt in 0_u8..16 {
        let probe = temp.join(format!(".amid-probe-{}-{attempt}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&probe)
        {
            Ok(file) => {
                let user = file.metadata().map(|meta| meta.uid());
                fs::remove_file(&probe)?;
                return Ok(user?);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(KeysError::Io(io::ErrorKind::AlreadyExists))
}
