//! Runs an RNode [`Session`] over a blocking port (decision register D57):
//! reads feed the session, what it asks to write is written, and every
//! byte each way and every event is handed to the caller, which keeps the
//! hardware record ADR 0005 asks for.
//!
//! The port's reads must time out, returning no bytes or a timed-out error,
//! so the session's deadlines are kept. `open_port`, with the `serial`
//! feature, opens a serial port that way.

use core::time::Duration;
use std::io::{self, ErrorKind, Read, Write};

use super::{Event, Output, Session};

/// Largest read from the port: bounds the frames one read yields.
pub const READ_LEN: usize = 512;

/// Something that passed on the port, at a time since it opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    /// Bytes written to the device.
    Wrote {
        /// When.
        at: Duration,
        /// What.
        bytes: Vec<u8>,
    },
    /// Bytes read from the device.
    Read {
        /// When.
        at: Duration,
        /// What.
        bytes: Vec<u8>,
    },
    /// An event from the session.
    Event {
        /// When.
        at: Duration,
        /// What.
        event: Event,
    },
}

impl Record {
    /// When it happened, since the port opened.
    #[must_use]
    pub const fn at(&self) -> Duration {
        match self {
            Self::Wrote { at, .. } | Self::Read { at, .. } | Self::Event { at, .. } => *at,
        }
    }
}

/// Runs `session` on `port` until `stop` or until the session fails, and
/// hands every [`Record`] to `record`. `now` gives the time since the port
/// opened.
///
/// # Errors
///
/// The first error reading or writing the port, other than an interrupted
/// or timed-out read.
pub fn drive<P: Read + Write>(
    port: &mut P,
    session: &mut Session,
    now: &mut impl FnMut() -> Duration,
    stop: Duration,
    record: &mut impl FnMut(Record),
) -> io::Result<()> {
    let mut buf = [0_u8; READ_LEN];
    loop {
        let at = now();
        if at >= stop || session.has_failed() {
            return Ok(());
        }
        apply(port, session.on_tick(at), at, record)?;
        let len = match port.read(&mut buf) {
            Ok(len) => len,
            Err(error) if retried(error.kind()) => 0,
            Err(error) => return Err(error),
        };
        let Some(bytes) = buf.get(..len).filter(|bytes| !bytes.is_empty()) else {
            continue;
        };
        let at = now();
        record(Record::Read {
            at,
            bytes: bytes.to_vec(),
        });
        apply(port, session.on_read(bytes, at), at, record)?;
    }
}

/// A read error that only means nothing arrived in time.
pub(super) const fn retried(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
    )
}

/// Writes what the session asked for, then records it and its events.
fn apply<P: Write>(
    port: &mut P,
    out: Output,
    at: Duration,
    record: &mut impl FnMut(Record),
) -> io::Result<()> {
    if !out.write.is_empty() {
        port.write_all(&out.write)?;
        port.flush()?;
        record(Record::Wrote {
            at,
            bytes: out.write,
        });
    }
    for event in out.events {
        record(Record::Event { at, event });
    }
    Ok(())
}
