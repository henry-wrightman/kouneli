//! Station identification on an amateur channel (spec §7, ADR 0015
//! decision 4): the operator's callsign, how often the station identifies,
//! and the frame it identifies in. No I/O: the transmit gate decides when.
//!
//! The frame is the reference's: the callsign's bytes, zero-padded to
//! [`CALLSIGN_FRAME_LEN`], shorter than any packet header, so other
//! Reticulum stations drop it quietly (ADR 0015, Observed).

use core::fmt;
use core::time::Duration;

/// Bytes in an identification frame, and the longest a callsign may be.
pub const CALLSIGN_FRAME_LEN: usize = 15;
const _: () = assert!(CALLSIGN_FRAME_LEN < kouneli_wire::HEADER_1_LEN);

/// The shortest callsign taken.
const CALLSIGN_MIN_LEN: usize = 3;

/// How often a station identifies unless the operator sets otherwise
/// (ADR 0015).
pub const IDENTIFICATION_INTERVAL: Duration = Duration::from_secs(600);

/// The shortest interval taken, so identification can't crowd the channel.
const INTERVAL_MIN: Duration = Duration::from_secs(60);

/// An operator's callsign: 3 to 15 ASCII letters, digits, slashes or
/// dashes, with a letter and a digit, as given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Callsign {
    /// The callsign, then zeros: its identification frame.
    frame: [u8; CALLSIGN_FRAME_LEN],
    len: usize,
}

/// Why a callsign or an interval was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentificationError {
    /// Not 3 to 15 ASCII letters, digits, slashes or dashes, with a letter
    /// and a digit.
    Callsign,
    /// Not 1 to 10 minutes.
    Interval,
}

impl fmt::Display for IdentificationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Callsign => "a callsign is 3 to 15 ASCII letters, digits, slashes or dashes",
            Self::Interval => "the identification interval is 1 to 10 minutes",
        })
    }
}

impl core::error::Error for IdentificationError {}

impl Callsign {
    /// `text` as a callsign.
    ///
    /// # Errors
    ///
    /// [`IdentificationError::Callsign`] unless it is 3 to 15 ASCII
    /// letters, digits, slashes or dashes, with a letter and a digit.
    pub fn new(text: &str) -> Result<Self, IdentificationError> {
        let bytes = text.as_bytes();
        let allowed = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-');
        if !(CALLSIGN_MIN_LEN..=CALLSIGN_FRAME_LEN).contains(&bytes.len())
            || !bytes.iter().all(allowed)
            || !bytes.iter().any(u8::is_ascii_alphabetic)
            || !bytes.iter().any(u8::is_ascii_digit)
        {
            return Err(IdentificationError::Callsign);
        }
        let mut frame = [0; CALLSIGN_FRAME_LEN];
        for (slot, byte) in frame.iter_mut().zip(bytes) {
            *slot = *byte;
        }
        Ok(Self {
            frame,
            len: bytes.len(),
        })
    }

    /// The callsign.
    #[must_use]
    pub fn as_str(&self) -> &str {
        let bytes = self.frame.get(..self.len).unwrap_or_default();
        // Only ASCII is ever stored.
        core::str::from_utf8(bytes).unwrap_or_default()
    }

    /// Its identification frame: the callsign, zero-padded to 15 bytes.
    #[must_use]
    pub const fn frame(&self) -> [u8; CALLSIGN_FRAME_LEN] {
        self.frame
    }
}

impl fmt::Display for Callsign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a station identifies: its callsign, and the longest it may go
/// between identifications while it transmits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Identification {
    callsign: Callsign,
    interval: Duration,
}

impl Identification {
    /// Identifying as `callsign` every `interval` while transmitting.
    ///
    /// # Errors
    ///
    /// [`IdentificationError::Interval`] unless `interval` is 1 to 10
    /// minutes.
    pub fn new(callsign: Callsign, interval: Duration) -> Result<Self, IdentificationError> {
        if !(INTERVAL_MIN..=IDENTIFICATION_INTERVAL).contains(&interval) {
            return Err(IdentificationError::Interval);
        }
        Ok(Self { callsign, interval })
    }

    /// Identifying as `callsign` every `interval`, however short: for tests
    /// alone, which can't wait a minute.
    #[cfg(test)]
    pub(crate) const fn every(callsign: Callsign, interval: Duration) -> Self {
        Self { callsign, interval }
    }

    /// Identifying as `callsign` every [`IDENTIFICATION_INTERVAL`].
    #[must_use]
    pub const fn with_default_interval(callsign: Callsign) -> Self {
        Self {
            callsign,
            interval: IDENTIFICATION_INTERVAL,
        }
    }

    /// The callsign.
    #[must_use]
    pub const fn callsign(&self) -> Callsign {
        self.callsign
    }

    /// The longest between identifications while transmitting.
    #[must_use]
    pub const fn interval(&self) -> Duration {
        self.interval
    }
}

/// When a station last identified, and whether it has sent since: the
/// transmit gate's record (spec §7).
#[derive(Clone, Copy, Debug)]
pub(super) struct Identifier {
    pub(super) identification: Identification,
    /// When the last identification was booked to start.
    last: Option<Duration>,
    /// Whether a packet was admitted since then, so it owes one at the end.
    pub(super) sent_since: bool,
}

impl Identifier {
    pub(super) const fn new(identification: Identification) -> Self {
        Self {
            identification,
            last: None,
            sent_since: false,
        }
    }

    /// Whether a frame over by `end` must wait for an identification: the
    /// station never identified, or one right after the frame would start
    /// more than the interval after the last.
    pub(super) fn needed_by(&self, end: Duration) -> bool {
        self.last.is_none_or(|last| end > self.interval_after(last))
    }

    /// When the station must next identify though nothing more is sent:
    /// the interval after the last, once it has sent since.
    pub(super) fn next_due(&self) -> Option<Duration> {
        self.last
            .filter(|_| self.sent_since)
            .map(|last| self.interval_after(last))
    }

    pub(super) const fn sent(&mut self) {
        self.sent_since = true;
    }

    pub(super) const fn identified(&mut self, at: Duration) {
        self.last = Some(at);
        self.sent_since = false;
    }

    fn interval_after(&self, last: Duration) -> Duration {
        last.saturating_add(self.identification.interval)
    }
}
