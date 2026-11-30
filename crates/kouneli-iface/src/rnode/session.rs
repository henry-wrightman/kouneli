//! The RNode session (ADR 0005, decision register D56), with no I/O: finds
//! the device, writes each setting and checks the device echoes it, then
//! takes received packets. The caller feeds it reads and the time since the
//! port opened, and writes what it returns.
//!
//! ADR 0005 forbids turning a radio on until a real device confirms the
//! facts it marks *Hardware*, so the session turns the radio off before any
//! other setting and never turns it on.

use core::fmt;
use core::mem::discriminant;
use core::time::Duration;

use super::{Command, DeviceFrame, RnodeError, encode_command, parse};
use kouneli_types::limits::MTU;

use crate::framing::{FrameDecoder, Framing};
use crate::radio::{
    Channel, CodingRate, Identification, LimitError, RadioRules, Region, RegionError,
    SpreadingFactor,
};

/// How long after the port opens the session first writes: the reference
/// waits about this long (ADR 0005). *Provisional.*
pub const OPEN_DELAY: Duration = Duration::from_secs(2);

/// How long the device has to answer each command. *Provisional.*
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

/// Frequency, bandwidth, TX power, spreading factor, coding rate, radio
/// state.
const SETTINGS: usize = 6;

/// How to set up the radio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RnodeConfig {
    /// The region whose limits apply (spec §7).
    pub region: Region,
    /// The channel.
    pub channel: Channel,
    /// The spreading factor.
    pub spreading_factor: SpreadingFactor,
    /// The coding rate.
    pub coding_rate: CodingRate,
    /// Transmit power in dBm.
    pub tx_power_dbm: u8,
    /// How the station identifies: needed on an amateur channel, refused on
    /// any other (spec §7, D106, D110).
    pub identification: Option<Identification>,
}

/// Why a configuration was refused before anything was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// The region doesn't allow the channel (RADIO-1).
    Region(RegionError),
    /// The frequency doesn't fit the device's 32-bit setting.
    Frequency {
        /// The channel's centre frequency.
        frequency_hz: u64,
    },
    /// The transmit power is above the region's limit on the channel.
    TxPower {
        /// The power asked for.
        dbm: u8,
        /// The most the region allows.
        max_dbm: u8,
    },
    /// The amateur region without a callsign to identify with (spec §7).
    Amateur,
    /// A callsign outside the amateur region (D106).
    CallsignOutsideAmateur,
    /// An identification interval too short to hold an identification and
    /// the longest packet after it.
    IntervalTooShort,
    /// The region's airtime limit couldn't be set up.
    Airtime(LimitError),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Region(error) => error.fmt(f),
            Self::Frequency { frequency_hz } => {
                write!(f, "an RNode can't be set to {frequency_hz} Hz")
            }
            Self::TxPower { dbm, max_dbm } => {
                write!(f, "{dbm} dBm is above the {max_dbm} dBm the region allows")
            }
            Self::Amateur => f.write_str("amateur use needs the operator's callsign"),
            Self::CallsignOutsideAmateur => {
                f.write_str("a callsign identifies a station on an amateur channel only")
            }
            Self::IntervalTooShort => {
                f.write_str("the identification interval can't hold an identification and a packet")
            }
            Self::Airtime(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for ConfigError {}

impl RnodeConfig {
    /// What the region allows on the channel, once the transmit power is
    /// within its limit (spec §7, D64).
    ///
    /// # Errors
    ///
    /// [`ConfigError::Amateur`] for the amateur region without a callsign,
    /// [`ConfigError::CallsignOutsideAmateur`] for a callsign elsewhere,
    /// [`ConfigError::Region`] if the region doesn't allow the channel, or
    /// [`ConfigError::TxPower`] if the power is above its limit.
    pub fn rules(&self) -> Result<RadioRules, ConfigError> {
        match (
            self.region == Region::Amateur,
            self.identification.is_some(),
        ) {
            (true, false) => return Err(ConfigError::Amateur),
            (false, true) => return Err(ConfigError::CallsignOutsideAmateur),
            _ => {}
        }
        let rules = self
            .region
            .rules(self.channel)
            .map_err(ConfigError::Region)?;
        match rules.max_tx_power_dbm {
            Some(max_dbm) if self.tx_power_dbm > max_dbm => Err(ConfigError::TxPower {
                dbm: self.tx_power_dbm,
                max_dbm,
            }),
            _ => Ok(rules),
        }
    }
}

/// Why a session failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// The device didn't answer a command in time.
    NoAnswer,
    /// The device answered detection, but not as an RNode does.
    NotAnRnode,
    /// The device echoed a setting other than the one written.
    Mismatch {
        /// The setting written.
        sent: Command,
        /// The setting echoed.
        got: Command,
    },
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAnswer => f.write_str("the RNode didn't answer in time"),
            Self::NotAnRnode => f.write_str("the device didn't answer as an RNode"),
            Self::Mismatch { sent, got } => {
                write!(f, "the RNode was sent {sent:?} but reported {got:?}")
            }
        }
    }
}

impl core::error::Error for SessionError {}

/// Something the caller should know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Every setting was echoed, the radio off first.
    Configured,
    /// The session failed, and acts on nothing more.
    Failed(SessionError),
    /// A packet the configured device received, unchecked.
    Packet(Vec<u8>),
    /// A frame the session didn't act on, named by its command byte.
    Other {
        /// Its command byte.
        command: u8,
    },
}

/// What one call asks of the caller: bytes to write, and events.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// Bytes to write to the device, in order.
    pub write: Vec<u8>,
    /// What happened, in order.
    pub events: Vec<Event>,
}

/// One RNode, from the port opening.
#[derive(Debug)]
pub struct Session {
    settings: [Command; SETTINGS],
    rules: RadioRules,
    decoder: FrameDecoder,
    state: State,
    bad_frames: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Waiting out [`OPEN_DELAY`].
    Starting,
    /// The detect request is written; its answer is due by `deadline`.
    Detecting {
        deadline: Duration,
    },
    /// `sent` is written; its echo is due by `deadline`, and setting `next`
    /// follows it.
    Configuring {
        sent: Command,
        next: usize,
        deadline: Duration,
    },
    Configured,
    Failed,
}

impl Session {
    /// A session for `config`, which writes nothing until [`OPEN_DELAY`].
    ///
    /// # Errors
    ///
    /// [`ConfigError`] if the region doesn't allow the channel or the
    /// transmit power, or the device can't be set to its frequency.
    pub fn new(config: RnodeConfig) -> Result<Self, ConfigError> {
        let channel = config.channel;
        let rules = config.rules()?;
        let frequency_hz = channel.frequency_hz;
        let frequency =
            u32::try_from(frequency_hz).map_err(|_| ConfigError::Frequency { frequency_hz })?;
        let settings = [
            // Off first, so the radio is off however the session ends.
            Command::RadioState(false),
            Command::Frequency(frequency),
            Command::Bandwidth(channel.bandwidth.hz()),
            Command::TxPower(config.tx_power_dbm),
            Command::SpreadingFactor(config.spreading_factor.get()),
            Command::CodingRate(config.coding_rate.denominator()),
        ];
        Ok(Self {
            settings,
            rules,
            // A packet and the command byte: no access codes on radios yet.
            decoder: FrameDecoder::with_framing(Framing::Kiss, MTU.saturating_add(1)),
            state: State::Starting,
            bad_frames: 0,
        })
    }

    /// What the region allows on the channel.
    #[must_use]
    pub const fn rules(&self) -> RadioRules {
        self.rules
    }

    /// Whether every setting was echoed.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.state == State::Configured
    }

    /// Whether the session failed, and so acts on nothing more.
    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.state == State::Failed
    }

    /// Frames dropped as malformed, so far.
    #[must_use]
    pub const fn bad_frames(&self) -> u64 {
        self.bad_frames.saturating_add(self.decoder.dropped())
    }

    /// When [`Session::on_tick`] next has something to do, if ever.
    #[must_use]
    pub const fn next_wake(&self) -> Option<Duration> {
        match self.state {
            State::Starting => Some(OPEN_DELAY),
            State::Detecting { deadline } | State::Configuring { deadline, .. } => Some(deadline),
            State::Configured | State::Failed => None,
        }
    }

    /// Acts on the time, `now` since the port opened.
    pub fn on_tick(&mut self, now: Duration) -> Output {
        let mut out = Output::default();
        if self.state == State::Starting && now >= OPEN_DELAY {
            out.write = encode_command(Command::Detect);
            self.state = State::Detecting {
                deadline: now.saturating_add(ANSWER_TIMEOUT),
            };
        }
        self.expire(now, &mut out);
        out
    }

    /// Fails the session if the answer awaited is overdue at `now`.
    fn expire(&mut self, now: Duration, out: &mut Output) {
        if let State::Detecting { deadline } | State::Configuring { deadline, .. } = self.state
            && now >= deadline
        {
            self.fail(SessionError::NoAnswer, out);
        }
    }

    /// Acts on bytes read from the device, `now` since the port opened. An
    /// answer read after its deadline is too late, whichever the caller
    /// called first.
    pub fn on_read(&mut self, bytes: &[u8], now: Duration) -> Output {
        let mut out = Output::default();
        self.expire(now, &mut out);
        for frame in self.decoder.push(bytes) {
            if self.state == State::Failed {
                break;
            }
            match parse(&frame) {
                Ok(device) => self.take(device, &frame, now, &mut out),
                Err(RnodeError::NotAnRnode) if matches!(self.state, State::Detecting { .. }) => {
                    self.fail(SessionError::NotAnRnode, &mut out);
                }
                Err(_) => self.bad_frames = self.bad_frames.saturating_add(1),
            }
        }
        out
    }

    fn take(&mut self, device: DeviceFrame<'_>, frame: &[u8], now: Duration, out: &mut Output) {
        match (self.state, device) {
            (State::Detecting { .. }, DeviceFrame::Detected) => self.write_setting(0, now, out),
            // Only a report of the setting written is its echo; others are
            // the device's own, which ADR 0005 leaves to hardware.
            (State::Configuring { sent, next, .. }, DeviceFrame::Setting(got))
                if discriminant(&sent) == discriminant(&got) =>
            {
                if sent == got {
                    self.write_setting(next, now, out);
                } else {
                    self.fail(SessionError::Mismatch { sent, got }, out);
                }
            }
            (State::Configured, DeviceFrame::Packet(packet)) => {
                out.events.push(Event::Packet(packet.to_vec()));
            }
            _ => {
                if let Some(&command) = frame.first() {
                    out.events.push(Event::Other { command });
                }
            }
        }
    }

    /// Writes setting `step`, or reports the device configured after the
    /// last.
    fn write_setting(&mut self, step: usize, now: Duration, out: &mut Output) {
        match self.settings.get(step) {
            Some(&setting) => {
                out.write.extend(encode_command(setting));
                self.state = State::Configuring {
                    sent: setting,
                    next: step.saturating_add(1),
                    deadline: now.saturating_add(ANSWER_TIMEOUT),
                };
            }
            None => {
                self.state = State::Configured;
                out.events.push(Event::Configured);
            }
        }
    }

    fn fail(&mut self, error: SessionError, out: &mut Output) {
        self.state = State::Failed;
        out.events.push(Event::Failed(error));
    }
}
