//! The keys file (spec §5, decision register D10, D34): the node's identity,
//! kept on the device and readable only by its user.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use kouneli_node::{IdentityKeys, SECRET_KEY_LEN, Zeroizing};
use nix::fcntl::{Flock, FlockArg, OFlag};

/// The keys file's name in the data directory.
pub const KEYS_FILE: &str = "keys";

/// Where a new keys file is written before it is renamed into place.
const PENDING_FILE: &str = "keys.new";

/// Held locked while keys are created, so only one process creates them.
const LOCK_FILE: &str = "keys.lock";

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

impl fmt::Display for KeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => {
                write!(f, "the data directory or the keys file couldn't be used: {kind}")
            }
            Self::Symlink => f.write_str("the keys file is a symlink"),
            Self::NotAFile => f.write_str(
                "the keys file or its lock file isn't a regular file, or changed while it was opened",
            ),
            Self::NotOwned => {
                f.write_str("the keys file or the data directory belongs to another user")
            }
            Self::Exposed => {
                f.write_str("the keys file's mode gives other users access; it must be 0600")
            }
            Self::DirectoryExposed => f.write_str("someone else can write to the data directory"),
            Self::Malformed => write!(f, "the keys file isn't {SECRET_KEY_LEN} bytes"),
        }
    }
}

impl std::error::Error for KeysError {}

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
        // Whatever stopped the lookup, such as no file yet or no permission,
        // either lets creation go ahead or stops it with its own error. An
        // existing file is never replaced: creation looks again under its lock.
        Err(_) => create(dir, user),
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
    // One byte more than the keys, to tell a long file from a whole one.
    let mut buf = Zeroizing::new([0_u8; SECRET_KEY_LEN + 1]);
    let read = read_up_to(&mut file, buf.as_mut())?;
    let bytes = buf.first_chunk::<SECRET_KEY_LEN>();
    match bytes {
        Some(bytes) if read == SECRET_KEY_LEN => Ok(IdentityKeys::from_secret_bytes(bytes)),
        _ => Err(KeysError::Malformed),
    }
}

/// Reads until `buf` is full or the file ends, and returns how much it read.
fn read_up_to(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0_usize;
    while let Some(rest) = buf.get_mut(filled..).filter(|rest| !rest.is_empty()) {
        match file.read(rest)? {
            0 => break,
            n => filled = filled.saturating_add(n),
        }
    }
    Ok(filled)
}

/// Writes new keys to a pending file, then renames it into place, so a crash
/// never leaves a short keys file. Creators take the lock first and check
/// again for keys under it, so a rename never replaces another process's
/// keys: those are loaded instead. No hard link, which Android refuses in an
/// app's data directory.
fn create(dir: &Path, user: u32) -> Result<IdentityKeys, KeysError> {
    // Not following a link, and not waiting on a FIFO, either of which the
    // user could have left there; then only a regular file will do.
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
        .open(dir.join(LOCK_FILE))?;
    if !lock.metadata()?.is_file() {
        return Err(KeysError::NotAFile);
    }
    // Released when `_held` drops, or by the system if the process dies.
    // Through `nix`: std's `File::lock` isn't built for Android.
    let _held = Flock::lock(lock, FlockArg::LockExclusive)
        .map_err(|(_, errno)| KeysError::from(io::Error::from(errno)))?;
    let keys = create_locked(dir, user)?;
    // Removed while still held, and only once the keys are in place: a
    // process waiting on it looks again once it holds it, and finds them.
    // One left by a crash or an error is reused.
    let _ = fs::remove_file(dir.join(LOCK_FILE));
    Ok(keys)
}

/// [`create`]'s work once it holds the lock.
fn create_locked(dir: &Path, user: u32) -> Result<IdentityKeys, KeysError> {
    let path = dir.join(KEYS_FILE);
    match fs::symlink_metadata(&path) {
        Ok(meta) => return load(&path, &meta, user),
        // Only keys that are surely absent are created: the rename would
        // replace any that are there.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let keys = IdentityKeys::generate().map_err(|_| KeysError::Io(io::ErrorKind::Other))?;
    let pending = dir.join(PENDING_FILE);
    // A leftover from a crash. If it can't be removed, creating it fails.
    let _ = fs::remove_file(&pending);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&pending)?;
    file.write_all(keys.to_secret_bytes().as_ref())?;
    file.sync_all()?;
    fs::rename(&pending, &path)?;
    File::open(dir)?.sync_all()?;
    Ok(keys)
}

/// The current user, with no `libc`: the owner of `/proc/self` where there
/// is one, as on Linux; otherwise the owner of a probe file created and
/// removed in the temporary directory.
pub fn current_user() -> Result<u32, KeysError> {
    if let Ok(meta) = fs::metadata("/proc/self") {
        return Ok(meta.uid());
    }
    let temp = std::env::temp_dir();
    for attempt in 0_u8..16 {
        let probe = temp.join(format!(".kounelid-probe-{}-{attempt}", std::process::id()));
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::{create, current_user, load_or_create};

    #[test]
    fn keys_that_appear_while_creating_are_loaded_not_replaced() {
        let dir = std::env::temp_dir().join(format!("kounelid-keys-race-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let first = load_or_create(&dir).unwrap();
        // As if another process created its keys just before this one.
        let raced = create(&dir, current_user().unwrap());
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(raced.unwrap().public(), first.public());
    }
}
