//! The listeners' limits as flags (ADR 0017 decision 6, D121), each applying
//! to every `--listen`: connections in all, from one IPv4 address or IPv6
//! /64, and from one IPv6 /48 (D119). A value of 0, or above routing's limit,
//! is refused rather than lowered, and the interface table must still have
//! room for them (D120).

use kouneli_iface::TcpConfig;

use crate::cli::ArgsError;
use crate::interface_args;

/// Connections each listener holds.
pub const CONNECTIONS: &str = "--listen-connections";
/// Connections each listener holds from one IPv4 address or IPv6 /64.
pub const PER_ADDRESS: &str = "--listen-per-address";
/// Connections each listener holds from one IPv6 /48.
pub const PER_SITE: &str = "--listen-per-site";
/// The flags this module takes.
pub const FLAGS: [&str; 3] = [CONNECTIONS, PER_ADDRESS, PER_SITE];

/// The listener flags seen so far.
#[derive(Debug, Default)]
pub(crate) struct ListenArgs {
    connections: Option<usize>,
    per_address: Option<usize>,
    per_site: Option<usize>,
}

impl ListenArgs {
    /// Takes `value` for `flag`, one of [`FLAGS`].
    pub(crate) fn take(&mut self, flag: &'static str, value: &str) -> Result<(), ArgsError> {
        let slot = match flag {
            CONNECTIONS => &mut self.connections,
            PER_ADDRESS => &mut self.per_address,
            PER_SITE => &mut self.per_site,
            _ => return Err(ArgsError::Unknown(flag.to_owned())),
        };
        let count = interface_args::count(flag, value)?;
        if slot.replace(count).is_some() {
            return Err(ArgsError::Repeated(flag));
        }
        Ok(())
    }

    /// The listeners' settings: `TcpConfig`'s defaults with the limits given.
    /// A limit given with no listener to take it is refused.
    pub(crate) fn finish(self, listening: bool) -> Result<TcpConfig, ArgsError> {
        let given = [
            (CONNECTIONS, self.connections),
            (PER_ADDRESS, self.per_address),
            (PER_SITE, self.per_site),
        ];
        if let Some((flag, _)) = given.iter().find(|(_, value)| value.is_some())
            && !listening
        {
            return Err(ArgsError::Needs(flag, "--listen"));
        }
        let defaults = TcpConfig::default();
        Ok(TcpConfig {
            max_connections: self.connections.unwrap_or(defaults.max_connections),
            max_per_address: self.per_address.unwrap_or(defaults.max_per_address),
            max_per_site: self.per_site.unwrap_or(defaults.max_per_site),
            ..defaults
        })
    }
}
