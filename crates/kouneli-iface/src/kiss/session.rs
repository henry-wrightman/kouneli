//! One KISS TNC, from the port opening (ADR 0015 decision 3, D101, D102).
//! The caller feeds it reads and the time since the port opened, and writes
//! what it returns.
//!
//! - **At start,** once the TNC has had [`OPEN_DELAY`] to wake, it writes the
//!   TNC's settings and full duplex off, and with flow control the
//!   reference's `0x0F 01` (D101).
//! - **Each packet** is one data frame on port 0: [`KissSession::frame`]
//!   makes it, and [`KissSession::sent`] records it once written, after the
//!   transmit gate has admitted it.
//! - **With flow control,** nothing more goes until the TNC answers with a
//!   `0x0F` frame, or [`READY_TIMEOUT`] passes. That protects the TNC's
//!   buffer; the gate alone keeps the region's airtime limit (RADIO-1).
//! - **From the TNC,** data on port 0 at least a packet header long goes up,
//!   from the start: the TNC is in KISS mode before its settings arrive.
//!   Data on other ports, other commands, other stations' identification
//!   and malformed frames are dropped and counted.

use core::time::Duration;

use kouneli_types::limits::MTU;
use kouneli_wire::HEADER_1_LEN;

use super::{KissConfig, KissConfigError};
use crate::framing::{FrameDecoder, Framing};

/// How long after the port opens the session first writes, for the TNC to
/// wake: the reference waits as long (D101). *Provisional.*
pub const OPEN_DELAY: Duration = Duration::from_secs(2);

/// How long the session waits for the TNC's READY before sending the next
/// frame anyway, as the reference does (D101). *Provisional.*
pub const READY_TIMEOUT: Duration = Duration::from_secs(5);

const DATA: u8 = 0x00;
/// The reference's own command, not KISS's: from the host it turns READY on,
/// from the TNC it says READY (D101).
const READY: u8 = 0x0F;

/// What a session has seen from the TNC, and how its READY waits ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KissStats {
    /// Packets passed up.
    pub packets: u64,
    /// Other stations' identification: short data frames of UTF-8 with no
    /// control characters, perhaps padded with zeros. Not malformed.
    pub identifications: u64,
    /// Data frames on a port other than 0.
    pub other_ports: u64,
    /// Command frames other than READY.
    pub commands: u64,
    /// READY frames, awaited or not.
    pub ready: u64,
    /// READY waits that ran out.
    pub ready_timeouts: u64,
    /// Frames that were too long, badly escaped, or short and not an
    /// identification.
    pub malformed: u64,
}

/// Why a packet can't be framed: it can never go, whenever it's tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KissSendError {
    /// An empty packet.
    Empty,
    /// A packet longer than the MTU.
    TooLong {
        /// Its length.
        len: usize,
    },
}

/// What one call asks of the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KissOutput {
    /// Bytes to write to the TNC, in order.
    pub writes: Vec<u8>,
    /// Packets the TNC received, unchecked, in order.
    pub packets: Vec<Vec<u8>>,
}

/// One KISS TNC, from the port opening.
#[derive(Debug)]
pub struct KissSession {
    config: KissConfig,
    settings: [(u8, u8); 5],
    configured: bool,
    /// While a READY is awaited, when the wait runs out.
    ready_due: Option<Duration>,
    decoder: FrameDecoder,
    stats: KissStats,
    /// Short frames that weren't identifications.
    short: u64,
}

impl KissSession {
    /// A session for `config`, which writes nothing until [`OPEN_DELAY`].
    ///
    /// # Errors
    ///
    /// [`KissConfigError`] if the region refuses the configuration, the TNC
    /// can't take a whole packet, a setting is too long, or its channel
    /// access could take longer than [`super::CHANNEL_ACCESS_MAX`].
    pub fn new(config: KissConfig) -> Result<Self, KissConfigError> {
        let settings = config.check()?;
        Ok(Self {
            config,
            settings,
            configured: false,
            ready_due: None,
            decoder: FrameDecoder::with_framing(Framing::Kiss, MTU.saturating_add(1)),
            stats: KissStats::default(),
            short: 0,
        })
    }

    /// Its configuration.
    #[must_use]
    pub const fn config(&self) -> &KissConfig {
        &self.config
    }

    /// Whether the settings are written.
    #[must_use]
    pub const fn is_configured(&self) -> bool {
        self.configured
    }

    /// What the session has seen so far.
    #[must_use]
    pub fn stats(&self) -> KissStats {
        KissStats {
            malformed: self.decoder.dropped().saturating_add(self.short),
            ..self.stats
        }
    }

    /// When [`KissSession::on_tick`] next has something to do, if ever.
    #[must_use]
    pub const fn next_wake(&self) -> Option<Duration> {
        if self.configured {
            self.ready_due
        } else {
            Some(OPEN_DELAY)
        }
    }

    /// Acts on the time, `now` since the port opened.
    pub fn on_tick(&mut self, now: Duration) -> KissOutput {
        let mut output = KissOutput::default();
        if !self.configured && now >= OPEN_DELAY {
            self.configured = true;
            for (command, value) in self.settings {
                output
                    .writes
                    .extend(Framing::Kiss.encode(&[command, value]));
            }
            if self.config.flow_control {
                output.writes.extend(Framing::Kiss.encode(&[READY, 0x01]));
            }
        }
        self.expire(now);
        output
    }

    /// Acts on bytes read from the TNC, `now` since the port opened. A wait
    /// that has run out by `now` ends as a timeout first, whichever the
    /// caller called first. READY carries no sequence, so a late READY for
    /// one frame ends the wait for the next, as with the reference.
    pub fn on_read(&mut self, bytes: &[u8], now: Duration) -> KissOutput {
        self.expire(now);
        let mut output = KissOutput::default();
        for frame in self.decoder.push(bytes) {
            if let Some(packet) = self.take(&frame) {
                output.packets.push(packet);
            }
        }
        output
    }

    /// Whether a packet may be handed over at `now`: the settings are
    /// written, and no READY is awaited. The transmit gate still decides
    /// when it may go on air.
    #[must_use]
    pub fn can_send(&self, now: Duration) -> bool {
        self.configured && self.ready_due.is_none_or(|due| now >= due)
    }

    /// `packet` as a data frame on port 0. It changes nothing: a caller
    /// that writes it calls [`KissSession::sent`].
    ///
    /// # Errors
    ///
    /// [`KissSendError`] for an empty packet, or one longer than the MTU.
    pub fn frame(packet: &[u8]) -> Result<Vec<u8>, KissSendError> {
        if packet.is_empty() {
            return Err(KissSendError::Empty);
        }
        if packet.len() > MTU {
            return Err(KissSendError::TooLong { len: packet.len() });
        }
        let mut content = Vec::with_capacity(packet.len().saturating_add(1));
        content.push(DATA);
        content.extend_from_slice(packet);
        Ok(Framing::Kiss.encode(&content))
    }

    /// Records that a frame was written at `now`: with flow control, the
    /// next waits for the TNC's READY.
    pub fn sent(&mut self, now: Duration) {
        self.expire(now);
        if self.config.flow_control {
            self.ready_due = Some(now.saturating_add(READY_TIMEOUT));
        }
    }

    /// Ends a READY wait that has run out at `now`, and counts it.
    fn expire(&mut self, now: Duration) {
        if self.ready_due.is_some_and(|due| now >= due) {
            self.ready_due = None;
            self.stats.ready_timeouts = self.stats.ready_timeouts.saturating_add(1);
        }
    }

    /// Takes one unescaped frame, and returns it as a packet if it is one.
    fn take(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        let Some((&kind, data)) = frame.split_first() else {
            self.short = self.short.saturating_add(1);
            return None;
        };
        // The high nibble is the port, the low the command.
        let (port, command) = (kind.checked_shr(4).unwrap_or(0), kind & 0x0F);
        let stats = &mut self.stats;
        let counter = match (command, port) {
            (DATA, 0) if data.len() >= HEADER_1_LEN => {
                stats.packets = stats.packets.saturating_add(1);
                return Some(data.to_vec());
            }
            (DATA, 0) if is_identification(data) => &mut stats.identifications,
            (DATA, 0) => &mut self.short,
            (DATA, _) => &mut stats.other_ports,
            // Any port: the reference ignores the port nibble. Like it, a
            // READY needs a byte after its command (D101).
            (READY, _) if !data.is_empty() => {
                self.ready_due = None;
                &mut stats.ready
            }
            _ => &mut stats.commands,
        };
        *counter = counter.saturating_add(1);
        None
    }
}

/// Whether `data`, shorter than a packet header, is a station's
/// identification: UTF-8 with no control characters, perhaps padded with
/// zeros (D101). A callsign of a header's length or more would go up as a
/// packet, and be dropped there as one that doesn't parse.
fn is_identification(data: &[u8]) -> bool {
    let end = data
        .iter()
        .rposition(|&byte| byte != 0)
        .map_or(0, |last| last.saturating_add(1));
    let callsign = data.get(..end).unwrap_or_default();
    core::str::from_utf8(callsign)
        .is_ok_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
}
