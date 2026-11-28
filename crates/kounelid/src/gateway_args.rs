//! The browser gateway's flags of `kounelid run` (spec §7, ADR 0014, D116):
//! where it listens, whose pages may connect, and how many at once.
//!
//! The gateway is off unless `--gateway` names its address (D12), given
//! once: one gateway a node. A node with a gateway relays, so it needs
//! `--transport`. With no `--gateway-origin`, only pages on this machine
//! may connect.

use std::net::SocketAddr;

use kouneli_ws::{CONNECTIONS_MAX, ORIGINS_MAX, Origins, OriginsError, WsConfig};

use crate::cli::ArgsError;
use crate::rnode_args::once;

/// The address the gateway listens on, behind the web server that
/// terminates TLS.
pub const GATEWAY: &str = "--gateway";
/// An origin whose pages may connect, such as `https://zone.example`.
pub const ORIGIN: &str = "--gateway-origin";
/// Connections held at once, 1 to 32 (16 unless given).
pub const CONNECTIONS: &str = "--gateway-connections";

/// Every gateway flag, each taking a value.
pub const FLAGS: [&str; 3] = [GATEWAY, ORIGIN, CONNECTIONS];

/// The gateway the flags describe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gateway {
    /// Where it listens.
    pub addr: SocketAddr,
    /// Whose pages may connect.
    pub origins: Origins,
    /// Its connections' settings, the cap among them.
    pub config: WsConfig,
}

/// The gateway flags as given.
#[derive(Debug, Default)]
pub(crate) struct GatewayArgs {
    addr: Option<SocketAddr>,
    origins: Vec<String>,
    connections: Option<usize>,
}

impl GatewayArgs {
    /// Takes one gateway flag and its value.
    pub(crate) fn take(&mut self, flag: &'static str, value: &str) -> Result<(), ArgsError> {
        let invalid = || ArgsError::Invalid(flag, value.to_owned());
        match flag {
            GATEWAY => once(&mut self.addr, flag, value.parse().map_err(|_| invalid())?),
            CONNECTIONS => {
                let cap = value
                    .parse()
                    .ok()
                    .filter(|n| (1..=CONNECTIONS_MAX).contains(n));
                once(&mut self.connections, flag, cap.ok_or_else(invalid)?)
            }
            _ => {
                if self.origins.len() == ORIGINS_MAX {
                    return Err(ArgsError::Origins(OriginsError::TooMany));
                }
                Origins::listed([value]).map_err(ArgsError::Origins)?;
                self.origins.push(value.to_owned());
                Ok(())
            }
        }
    }

    /// The gateway, if `--gateway` was given, for a node that relays if
    /// `transport`.
    pub(crate) fn finish(self, transport: bool) -> Result<Option<Gateway>, ArgsError> {
        let Some(addr) = self.addr else {
            return match (self.origins.is_empty(), self.connections) {
                (false, _) => Err(ArgsError::Needs(ORIGIN, GATEWAY)),
                (true, Some(_)) => Err(ArgsError::Needs(CONNECTIONS, GATEWAY)),
                (true, None) => Ok(None),
            };
        };
        if !transport {
            return Err(ArgsError::Needs(GATEWAY, "--transport"));
        }
        let origins = if self.origins.is_empty() {
            Origins::loopback()
        } else {
            Origins::listed(self.origins.iter().map(String::as_str)).map_err(ArgsError::Origins)?
        };
        let mut config = WsConfig::default();
        if let Some(cap) = self.connections {
            config.max_connections = cap;
        }
        Ok(Some(Gateway {
            addr,
            origins,
            config,
        }))
    }
}

#[cfg(test)]
mod tests;
