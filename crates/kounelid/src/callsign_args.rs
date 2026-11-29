//! The station identification flags of `kounelid run` (spec §7, ADR 0015,
//! D106, D111): the operator's callsign, which a radio in the amateur region
//! needs, and how often the station identifies while it transmits. One
//! station, so one callsign, for whichever radios are in the amateur region.

use core::time::Duration;

use kouneli_iface::radio::{Callsign, Identification, Region};

use crate::cli::{ArgsError, RunConfig};
use crate::rnode_args::once;

/// The operator's callsign, which a radio in the amateur region needs.
pub const CALLSIGN: &str = "--callsign";
/// Minutes between identifications while transmitting: 1 to 10, and 10
/// unless given.
pub const IDENTIFY_EVERY: &str = "--identify-every";

/// Every identification flag.
pub const FLAGS: [&str; 2] = [CALLSIGN, IDENTIFY_EVERY];

/// The identification flags seen so far.
#[derive(Debug, Default)]
pub(crate) struct CallsignArgs {
    callsign: Option<Callsign>,
    interval: Option<Duration>,
}

impl CallsignArgs {
    /// Takes `value` for `flag`, one of [`FLAGS`].
    pub(crate) fn take(&mut self, flag: &'static str, value: &str) -> Result<(), ArgsError> {
        let invalid = || ArgsError::Invalid(flag, value.to_owned());
        match flag {
            CALLSIGN => once(
                &mut self.callsign,
                flag,
                Callsign::new(value).map_err(|_| invalid())?,
            ),
            IDENTIFY_EVERY => once(
                &mut self.interval,
                flag,
                minutes(value).ok_or_else(invalid)?,
            ),
            _ => Err(ArgsError::Unknown(flag.to_owned())),
        }
    }

    /// How the station identifies, if a callsign was given. An interval
    /// without one is refused, so a mistake shows.
    pub(crate) fn finish(self) -> Result<Option<Identification>, ArgsError> {
        let Some(callsign) = self.callsign else {
            return match self.interval {
                Some(_) => Err(ArgsError::Needs(IDENTIFY_EVERY, CALLSIGN)),
                None => Ok(None),
            };
        };
        let Some(interval) = self.interval else {
            return Ok(Some(Identification::with_default_interval(callsign)));
        };
        Identification::new(callsign, interval)
            .map(Some)
            .map_err(|_| ArgsError::Invalid(IDENTIFY_EVERY, (interval.as_secs() / 60).to_string()))
    }
}

/// The identification a radio in `region` takes: only one in the amateur
/// region identifies, and the region's rules refuse a callsign elsewhere.
pub(crate) fn for_region(
    identification: Option<Identification>,
    region: Region,
) -> Option<Identification> {
    identification.filter(|_| region == Region::Amateur)
}

/// Refuses a callsign that no radio took: one given without a radio in the
/// amateur region.
pub(crate) fn check_taken(
    config: &RunConfig,
    identification: Option<Identification>,
) -> Result<(), ArgsError> {
    let rnode = config
        .rnode
        .as_deref()
        .map(|(_, rnode)| rnode.identification);
    let kiss = config.kiss.as_deref().map(|(_, kiss)| kiss.identification);
    let taken = [rnode, kiss]
        .into_iter()
        .flatten()
        .any(|taken| taken.is_some());
    if identification.is_some() && !taken {
        return Err(ArgsError::NotAmateur(CALLSIGN));
    }
    Ok(())
}

/// 1 to 10 whole minutes, in digits only.
fn minutes(value: &str) -> Option<Duration> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let minutes: u64 = value.parse().ok()?;
    (1..=10)
        .contains(&minutes)
        .then(|| Duration::from_secs(minutes.saturating_mul(60)))
}

#[cfg(test)]
mod tests;
