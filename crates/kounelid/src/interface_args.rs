//! Room in the node's interface table (ADR 0017 decision 4, D120). Every
//! connection a listener or the gateway accepts takes an interface, as does
//! each interface the daemon opens itself, and one past the table is closed.
//! So `kounelid run` refuses a configuration whose accepted connections
//! could take the room its own interfaces need: an attacker filling the
//! listeners would also shut out a redial to a validator. `--interfaces`
//! raises the table, up to routing's limit.

use kouneli_node::INTERFACES_MAX;

use crate::cli::{ArgsError, RunConfig};

/// How many interfaces the node tracks.
pub const INTERFACES: &str = "--interfaces";
/// The flag this module takes.
pub const FLAGS: [&str; 1] = [INTERFACES];

/// The table's size unless `--interfaces` is given (D8).
const DEFAULT: usize = 64;

/// Takes `--interfaces`: once, from 1 to [`INTERFACES_MAX`].
pub(crate) fn take(slot: &mut Option<u16>, value: &str) -> Result<(), ArgsError> {
    let count = u16::try_from(count(INTERFACES, value)?)
        .map_err(|_| ArgsError::Invalid(INTERFACES, value.to_owned()))?;
    if slot.replace(count).is_some() {
        return Err(ArgsError::Repeated(INTERFACES));
    }
    Ok(())
}

/// A count for `flag`, from 1 to [`INTERFACES_MAX`]: no more interfaces
/// than routing could ever track.
pub(crate) fn count(flag: &'static str, value: &str) -> Result<usize, ArgsError> {
    value
        .parse()
        .ok()
        .filter(|n| (1..=INTERFACES_MAX).contains(n))
        .ok_or_else(|| ArgsError::Invalid(flag, value.to_owned()))
}

/// The most interfaces `config` could have open at once: every listener and
/// the gateway full, and each interface the daemon opens itself. A dialled
/// connection is dialled again only after it closes, so each takes one.
pub fn needed(config: &RunConfig) -> usize {
    let per_listener = config.listen_config.max_connections;
    let gateway = config
        .gateway
        .as_deref()
        .map_or(0, |gateway| gateway.config.max_connections);
    let radios =
        usize::from(config.rnode.is_some()).saturating_add(usize::from(config.kiss.is_some()));
    config
        .listen
        .len()
        .saturating_mul(per_listener)
        .saturating_add(gateway)
        .saturating_add(config.connect.len())
        .saturating_add(config.udp.len())
        .saturating_add(radios)
}

/// Refuses `config` if it could need more interfaces than the node tracks.
pub(crate) fn check(config: &RunConfig) -> Result<(), ArgsError> {
    let room = config.interfaces.map_or(DEFAULT, usize::from);
    let needed = needed(config);
    if needed > room {
        return Err(ArgsError::Interfaces { needed, room });
    }
    Ok(())
}
