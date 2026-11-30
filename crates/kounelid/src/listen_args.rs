//! The listeners' limits as flags (ADR 0017 decision 6, D121), each applying
//! to every `--listen`: connections in all, from one IPv4 address or IPv6
//! /64, and from one IPv6 /48 (D119). A value of 0, or above routing's limit,
//! is refused rather than lowered, and the interface table must still have
//! room for them (D120).
//!
//! `--listen-peers FILE` lists address blocks whose connections the
//! listeners never evict, and `--listen-kept N` keeps that many of each
//! listener's connections for them (ADR 0017 decision 3, D128, D129). The
//! file is read while parsing, so a bad one starts nothing.

use std::fs::File;
use std::io::Read;
use std::sync::Arc;

use kouneli_iface::{PeerList, TcpConfig};

use crate::cli::ArgsError;
use crate::interface_args;

/// Connections each listener holds.
pub const CONNECTIONS: &str = "--listen-connections";
/// Connections each listener holds from one IPv4 address or IPv6 /64.
pub const PER_ADDRESS: &str = "--listen-per-address";
/// Connections each listener holds from one IPv6 /48.
pub const PER_SITE: &str = "--listen-per-site";
/// The file listing peers' address blocks.
pub const PEERS: &str = "--listen-peers";
/// Each listener's connections kept for listed peers.
pub const KEPT: &str = "--listen-kept";
/// The flags this module takes.
pub const FLAGS: [&str; 5] = [CONNECTIONS, PER_ADDRESS, PER_SITE, PEERS, KEPT];
/// The longest peer list file read: 256 blocks with room for comments.
pub const PEERS_FILE_MAX: usize = 65_536;

/// The listener flags seen so far.
#[derive(Debug, Default)]
pub(crate) struct ListenArgs {
    connections: Option<usize>,
    per_address: Option<usize>,
    per_site: Option<usize>,
    peers: Option<PeerList>,
    kept: Option<usize>,
}

impl ListenArgs {
    /// Takes `value` for `flag`, one of [`FLAGS`].
    pub(crate) fn take(&mut self, flag: &'static str, value: &str) -> Result<(), ArgsError> {
        if flag == PEERS {
            if self.peers.is_some() {
                return Err(ArgsError::Repeated(flag));
            }
            self.peers = Some(peers(value)?);
            return Ok(());
        }
        let slot = match flag {
            CONNECTIONS => &mut self.connections,
            PER_ADDRESS => &mut self.per_address,
            PER_SITE => &mut self.per_site,
            KEPT => &mut self.kept,
            _ => return Err(ArgsError::Unknown(flag.to_owned())),
        };
        let count = interface_args::count(flag, value)?;
        if slot.replace(count).is_some() {
            return Err(ArgsError::Repeated(flag));
        }
        Ok(())
    }

    /// The listeners' settings: `TcpConfig`'s defaults with the limits given.
    /// A limit given with no listener to take it is refused, as are kept
    /// slots with no list or more than the connections.
    pub(crate) fn finish(self, listening: bool) -> Result<TcpConfig, ArgsError> {
        let given = [
            (CONNECTIONS, self.connections.is_some()),
            (PER_ADDRESS, self.per_address.is_some()),
            (PER_SITE, self.per_site.is_some()),
            (PEERS, self.peers.is_some()),
            (KEPT, self.kept.is_some()),
        ];
        if let Some((flag, _)) = given.iter().find(|(_, given)| *given)
            && !listening
        {
            return Err(ArgsError::Needs(flag, "--listen"));
        }
        let defaults = TcpConfig::default();
        let max_connections = self.connections.unwrap_or(defaults.max_connections);
        if let Some(kept) = self.kept {
            if self.peers.is_none() {
                return Err(ArgsError::Needs(KEPT, PEERS));
            }
            if kept > max_connections {
                return Err(ArgsError::Invalid(KEPT, kept.to_string()));
            }
        }
        Ok(TcpConfig {
            max_connections,
            max_per_address: self.per_address.unwrap_or(defaults.max_per_address),
            max_per_site: self.per_site.unwrap_or(defaults.max_per_site),
            peers: Arc::new(self.peers.unwrap_or_default()),
            kept_slots: self.kept.unwrap_or(0),
            ..defaults
        })
    }
}

/// The blocks the file at `path` lists. An unreadable, empty or too large
/// file is refused, as is one that isn't UTF-8 or isn't a regular file,
/// such as a FIFO, which could leave parsing waiting.
fn peers(path: &str) -> Result<PeerList, ArgsError> {
    let invalid = || ArgsError::Invalid(PEERS, path.to_owned());
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Err(invalid());
    }
    let mut text = String::new();
    let limit = u64::try_from(PEERS_FILE_MAX).map_or(u64::MAX, |max| max.saturating_add(1));
    File::open(path)
        .and_then(|file| file.take(limit).read_to_string(&mut text))
        .map_err(|_| invalid())?;
    if text.len() > PEERS_FILE_MAX {
        return Err(invalid());
    }
    let list = PeerList::parse(&text).map_err(ArgsError::PeerList)?;
    if list.is_empty() {
        return Err(invalid());
    }
    Ok(list)
}

#[cfg(test)]
mod tests;
