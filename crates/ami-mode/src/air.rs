//! A LoRa interface's timing, as its driver knows it (ADR 0016 decisions 4
//! and 5, D90): how long a group proof takes on the air there, how long the
//! radio takes to start a frame, its access rule's longest backoff, and the
//! airtime it may spend in an hour. Only an interface given its timing
//! carries group packets.

use core::fmt;
use core::time::Duration;

/// The guard each reply slot adds to a proof's airtime and the radio's
/// turnaround (ADR 0016 decision 5).
pub const SLOT_GUARD: Duration = Duration::from_millis(20);

/// A group proof's length on the wire: a proof packet's 19-byte header, the
/// member's 64-byte signature and its 1-byte rank (ADR 0016 decision 5).
pub const GROUP_PROOF_LEN: usize = 19 + 64 + 1;

/// The longest backoff an access rule may have: beyond it, a deadline would
/// keep the sender silent for longer than it is worth.
pub const BACKOFF_MAX: Duration = Duration::from_secs(60);

/// Group proofs' budget an hour where the region sets no airtime limit: a
/// quarter of 1% of an hour, as where the common limit applies
/// (*provisional*).
pub const NO_LIMIT_PROOF_BUDGET: Duration = Duration::from_secs(9);

const HOUR: Duration = Duration::from_secs(3_600);

/// Proofs whose airtime bounds a packet's: the MTU over a proof's length,
/// rounded up.
const PACKET_PROOFS: u32 = 6;

/// Why a timing was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AirTimingError {
    /// A proof takes no time on the air.
    Proof,
    /// A reply slot would be longer than the 2-byte slot length holds, in
    /// milliseconds.
    Slot,
    /// The backoff is above [`BACKOFF_MAX`].
    Backoff,
    /// The hourly allowance is zero or more than an hour.
    Allowance,
    /// A quarter of the hourly allowance, all group proofs may spend, can't
    /// pay for one proof: no member could ever prove a group packet here.
    Budget,
    /// The guard makes the slot longer than four times a proof and the
    /// turnaround, so this node would refuse its own slot as a member.
    Guard,
}

impl fmt::Display for AirTimingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Proof => "a group proof takes no time on the air",
            Self::Slot => "a reply slot would be longer than 65,535 ms",
            Self::Backoff => "the access rule's backoff is above a minute",
            Self::Allowance => "the hourly airtime allowance is zero or above an hour",
            Self::Budget => "a quarter of the hourly allowance can't pay for one group proof",
            Self::Guard => "the slot's guard is too long for a proof this short",
        })
    }
}

impl core::error::Error for AirTimingError {}

/// A LoRa interface's timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AirTiming {
    proof_airtime: Duration,
    turnaround: Duration,
    max_backoff: Duration,
    hourly_allowance: Option<Duration>,
    slot_ms: u16,
}

impl AirTiming {
    /// The timing of an interface where a group proof takes `proof_airtime`
    /// on the air, the radio takes `turnaround` to start a frame, its access
    /// rule waits at most `max_backoff` once the channel clears, and it may
    /// transmit for `hourly_allowance` an hour, or without limit.
    ///
    /// # Errors
    ///
    /// An [`AirTimingError`] for a value out of range.
    pub fn new(
        proof_airtime: Duration,
        turnaround: Duration,
        max_backoff: Duration,
        hourly_allowance: Option<Duration>,
    ) -> Result<Self, AirTimingError> {
        if proof_airtime.is_zero() {
            return Err(AirTimingError::Proof);
        }
        if max_backoff > BACKOFF_MAX {
            return Err(AirTimingError::Backoff);
        }
        if hourly_allowance.is_some_and(|a| a.is_zero() || a > HOUR) {
            return Err(AirTimingError::Allowance);
        }
        let slot = proof_airtime
            .checked_add(turnaround)
            .and_then(|own| own.checked_add(SLOT_GUARD))
            .ok_or(AirTimingError::Slot)?;
        let slot_ms = u16::try_from(ceil_ms(slot)).map_err(|_| AirTimingError::Slot)?;
        let timing = Self {
            proof_airtime,
            turnaround,
            max_backoff,
            hourly_allowance,
            slot_ms,
        };
        if !timing.plausible_slot(slot_ms) {
            return Err(AirTimingError::Guard);
        }
        if timing.proof_budget() < proof_airtime {
            return Err(AirTimingError::Budget);
        }
        Ok(timing)
    }

    /// How long a group proof takes on the air.
    #[must_use]
    pub const fn proof_airtime(&self) -> Duration {
        self.proof_airtime
    }

    /// How long the radio takes to start a frame.
    #[must_use]
    pub const fn turnaround(&self) -> Duration {
        self.turnaround
    }

    /// The access rule's longest backoff once the channel clears.
    #[must_use]
    pub const fn max_backoff(&self) -> Duration {
        self.max_backoff
    }

    /// The airtime the interface may spend in an hour, if limited.
    #[must_use]
    pub const fn hourly_allowance(&self) -> Option<Duration> {
        self.hourly_allowance
    }

    /// An upper bound on a group packet's airtime: a packet of up to the MTU
    /// takes no longer than six proofs of 84 bytes, each with its preamble.
    /// The sender's deadline counts from when the packet left plus this, as
    /// the engine can't see when it ends on the air (D93).
    #[must_use]
    pub fn packet_airtime_bound(&self) -> Duration {
        self.proof_airtime.saturating_mul(PACKET_PROOFS)
    }

    /// The reply slot this node sets as a sender, in whole milliseconds: a
    /// proof's airtime, the turnaround and [`SLOT_GUARD`], rounded up.
    #[must_use]
    pub const fn slot_ms(&self) -> u16 {
        self.slot_ms
    }

    /// Whether a sender's `slot_ms` is plausible here, as a member: no
    /// shorter than this node's own proof airtime and turnaround, and no
    /// longer than four times that. A member doesn't prove a packet whose
    /// slot falls outside (ADR 0016 decision 5).
    #[must_use]
    pub fn plausible_slot(&self, slot_ms: u16) -> bool {
        let own = ceil_ms(self.proof_airtime.saturating_add(self.turnaround));
        let slot = u128::from(slot_ms);
        own <= slot && slot <= own.saturating_mul(4)
    }

    /// The airtime this node may spend on group proofs in an hour, across
    /// every sender: a quarter of its allowance, or [`NO_LIMIT_PROOF_BUDGET`]
    /// where the region sets none, so a member holding a sender's key can't
    /// make the others prove without end (ADR 0016 decision 5).
    #[must_use]
    pub fn proof_budget(&self) -> Duration {
        self.hourly_allowance
            .and_then(|allowance| allowance.checked_div(4))
            .unwrap_or(NO_LIMIT_PROOF_BUDGET)
    }
}

/// `duration` in whole milliseconds, rounded up.
fn ceil_ms(duration: Duration) -> u128 {
    duration.as_micros().div_ceil(1_000)
}
