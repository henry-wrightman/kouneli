//! The emission-time file (spec §8, invariant ROUTE-2, decision register
//! D58): the last emission time the node put in an announce, as a decimal
//! number, so a restarted node's announces are still later than its last
//! ones when its clock is behind or unset. It sits in the data directory,
//! which the keys file's checks have already found safe.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use kouneli_node::{EMISSION_RETRY, EMISSION_TIME_MAX, Engine};

use crate::keys::current_user;

/// The file's name in the data directory.
pub const EMISSION_FILE: &str = "emission-time";

/// Where a new value is written before it is renamed into place.
const PENDING_FILE: &str = "emission-time.new";

/// The longest file read: more digits than any valid time.
const READ_MAX: usize = 32;

/// Write permission for group and others.
const OTHERS_WRITE: u32 = 0o022;

/// How long to wait after a failed write before trying again, as the
/// driver looks again then (D58). Frames wait meanwhile.
pub(crate) const RETRY_AFTER: Duration = Duration::from_millis(EMISSION_RETRY.0);

/// Why the emission-time file couldn't be read.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EmissionError {
    /// Reading failed.
    Io(io::ErrorKind),
    /// The file is a symlink.
    Symlink,
    /// The file isn't a regular file, or changed while it was opened.
    NotAFile,
    /// The file belongs to another user, who could change the time.
    NotOwned,
    /// Someone else can write the file, so could set a time that stops the
    /// node announcing.
    Exposed,
    /// The file doesn't hold a time: a decimal number of at most 2^40 - 1.
    Malformed,
}

impl From<io::Error> for EmissionError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

impl fmt::Display for EmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => {
                write!(
                    f,
                    "the emission-time file couldn't be checked or read: {kind}"
                )
            }
            Self::Symlink => f.write_str("the emission-time file is a symlink"),
            Self::NotAFile => f.write_str(
                "the emission-time file isn't a regular file, or changed while it was opened",
            ),
            Self::NotOwned => f.write_str("the emission-time file belongs to another user"),
            Self::Exposed => f.write_str("someone else can write the emission-time file"),
            Self::Malformed => f.write_str("the emission-time file doesn't hold a valid time"),
        }
    }
}

impl std::error::Error for EmissionError {}

/// The emission-time file in one data directory.
#[derive(Debug)]
pub struct EmissionStore {
    dir: PathBuf,
    last: u64,
    failed_at: Option<Instant>,
    /// Writes that failed.
    failures: u64,
}

impl EmissionStore {
    /// The file in `dir`, which [`crate::keys::load_or_create`] has
    /// checked. With no file yet, the last time is 0.
    ///
    /// # Errors
    ///
    /// An [`EmissionError`] if the file is a symlink, not a regular file,
    /// can't be read, or doesn't hold a time. It is reported, never
    /// replaced.
    pub fn open(dir: &Path) -> Result<Self, EmissionError> {
        let path = dir.join(EMISSION_FILE);
        let last = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
            Ok(meta) => {
                check(&meta)?;
                read_time(&path, &meta)?
            }
        };
        Ok(Self {
            dir: dir.to_owned(),
            last,
            failed_at: None,
            failures: 0,
        })
    }

    /// The last time stored.
    #[must_use]
    pub const fn last(&self) -> u64 {
        self.last
    }

    /// Stores the time `engine` needs stored, if any, and tells it. While a
    /// write is failing it tries again at most once a [`RETRY_AFTER`].
    fn store_for(&mut self, engine: &mut Engine) {
        let Some(time) = engine.emission_to_store() else {
            return;
        };
        if self.failed_at.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return;
        }
        if self.write(time).is_ok() {
            self.last = time;
            self.failed_at = None;
            engine.emission_stored(time);
        } else {
            self.failed_at = Some(Instant::now());
            self.failures = self.failures.saturating_add(1);
        }
    }

    /// Writes `time` to a pending file, then renames it into place, so a
    /// crash leaves the old time or the new one, never a part.
    fn write(&self, time: u64) -> io::Result<()> {
        let pending = self.dir.join(PENDING_FILE);
        // A leftover from a crash. If it can't be removed, creating it fails;
        // creating a new file never follows a symlink.
        let _ = fs::remove_file(&pending);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending)?;
        file.write_all(format!("{time}\n").as_bytes())?;
        file.sync_all()?;
        fs::rename(&pending, self.dir.join(EMISSION_FILE))?;
        File::open(&self.dir)?.sync_all()
    }
}

/// Refuses a symlink, anything but a regular file, and a file another user
/// owns or can write.
fn check(meta: &fs::Metadata) -> Result<(), EmissionError> {
    if meta.file_type().is_symlink() {
        return Err(EmissionError::Symlink);
    }
    // Checked before opening, which would wait for ever on a FIFO.
    if !meta.is_file() {
        return Err(EmissionError::NotAFile);
    }
    let user = current_user().map_err(|_| EmissionError::Io(io::ErrorKind::Other))?;
    if meta.uid() != user {
        return Err(EmissionError::NotOwned);
    }
    if meta.mode() & OTHERS_WRITE != 0 {
        return Err(EmissionError::Exposed);
    }
    Ok(())
}

fn read_time(path: &Path, checked: &fs::Metadata) -> Result<u64, EmissionError> {
    let file = File::open(path)?;
    let opened = file.metadata()?;
    if (opened.dev(), opened.ino()) != (checked.dev(), checked.ino()) {
        return Err(EmissionError::NotAFile);
    }
    // One byte more than the longest accepted, to tell a long file apart.
    let mut bytes = Vec::new();
    file.take(
        u64::try_from(READ_MAX)
            .unwrap_or(u64::MAX)
            .saturating_add(1),
    )
    .read_to_end(&mut bytes)?;
    let digits = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    if bytes.len() > READ_MAX || digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(EmissionError::Malformed);
    }
    core::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|&time| time <= EMISSION_TIME_MAX)
        .ok_or(EmissionError::Malformed)
}

/// Writes of the file that failed, if the node keeps one.
pub(crate) fn writes_failed(store: &Mutex<Option<EmissionStore>>) -> u64 {
    store
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(0, |store| store.failures)
}

/// Stores the time `engine` needs stored, if the node keeps a file.
pub(crate) fn store_due(store: &Mutex<Option<EmissionStore>>, engine: &mut Engine) {
    if let Some(store) = store
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        store.store_for(engine);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use kouneli_core::{Aspect, InboundConfig, Inboxes};
    use kouneli_node::{EMISSION_RESERVE, Engine, IdentityKeys, Millis, RouterConfig};

    use super::{EmissionStore, RETRY_AFTER};

    #[test]
    fn a_failed_write_holds_frames_and_waits_before_trying_again() {
        let name = format!("kounelid-emission-retry-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let mode = |bits| fs::set_permissions(&dir, fs::Permissions::from_mode(bits)).unwrap();
        mode(0o700);
        let mut store = EmissionStore::open(&dir).unwrap();
        let inboxes = Inboxes::new(InboundConfig::default());
        let keys = IdentityKeys::generate().unwrap();
        let mut engine = Engine::new(keys, RouterConfig::default(), inboxes).unwrap();
        engine.keep_emission_times(store.last());
        engine.register(&Aspect::new("ithrane.zone").unwrap(), Millis(0));
        // The pending file can't be created in a read-only directory.
        mode(0o500);
        store.store_for(&mut engine);
        assert_eq!(engine.emission_to_store(), Some(1 + EMISSION_RESERVE));
        assert_eq!(store.failures, 1);
        // Writable again, but within a second of the failure: not yet.
        mode(0o700);
        store.store_for(&mut engine);
        assert_eq!(engine.emission_to_store(), Some(1 + EMISSION_RESERVE));
        assert_eq!(store.failures, 1);
        store.failed_at = store.failed_at.and_then(|at| at.checked_sub(RETRY_AFTER));
        store.store_for(&mut engine);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(engine.emission_to_store(), None);
        assert_eq!(store.last(), 1 + EMISSION_RESERVE);
    }
}
