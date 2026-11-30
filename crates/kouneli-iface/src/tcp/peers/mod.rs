//! Address blocks whose connections a listener keeps room for (ADR 0017
//! decision 3): at most [`PEERS_MAX`], one per line as `address/prefix` or
//! a bare address, with `#` comments. An IPv4 block holds its addresses,
//! whether a peer comes as IPv4 or IPv4-mapped IPv6, and no other IPv6
//! address.

use std::fmt;
use std::net::IpAddr;

/// Blocks a list holds at most.
pub const PEERS_MAX: usize = 256;

/// The leading bits IPv4-mapped IPv6 addresses share, `::ffff:0:0/96`.
const MAPPED_BITS: u8 = 96;

/// Listed peers' address blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PeerList {
    /// Each block's address as 128 bits, IPv4 mapped, and its prefix.
    blocks: Vec<(u128, u8)>,
}

/// Why a peer list was refused. Lines count from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PeerListError {
    /// The line is neither an address nor `address/prefix`, or the prefix
    /// is longer than the address.
    Malformed { line: usize },
    /// The address has bits set past its prefix, which is likely a typo.
    HostBits { line: usize },
    /// More than `max` blocks.
    TooMany { max: usize },
}

impl fmt::Display for PeerListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { line } => write!(f, "line {line}: not an address or a block"),
            Self::HostBits { line } => {
                write!(f, "line {line}: the address has bits set past the prefix")
            }
            Self::TooMany { max } => write!(f, "more than {max} blocks"),
        }
    }
}

impl std::error::Error for PeerListError {}

impl PeerList {
    /// The blocks `text` lists, one per line.
    ///
    /// # Errors
    ///
    /// The first line that isn't a block, or [`PeerListError::TooMany`].
    pub fn parse(text: &str) -> Result<Self, PeerListError> {
        let mut blocks = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line_number = index.saturating_add(1);
            let entry = line.split('#').next().unwrap_or("").trim();
            if entry.is_empty() {
                continue;
            }
            if blocks.len() >= PEERS_MAX {
                return Err(PeerListError::TooMany { max: PEERS_MAX });
            }
            blocks.push(block(entry, line_number)?);
        }
        Ok(Self { blocks })
    }

    /// Whether a block holds `address`.
    #[must_use]
    pub fn contains(&self, address: IpAddr) -> bool {
        let bits = bits(address);
        self.blocks
            .iter()
            .any(|&(prefix, len)| (bits ^ prefix) & mask(len) == 0)
    }

    /// How many blocks the list holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Whether the list holds no block.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// One block, as its address's 128 bits and its prefix on them.
fn block(entry: &str, line: usize) -> Result<(u128, u8), PeerListError> {
    let malformed = PeerListError::Malformed { line };
    let (address, prefix) = match entry.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (entry, None),
    };
    let address: IpAddr = address.parse().map_err(|_| malformed)?;
    let (width, offset) = match address {
        IpAddr::V4(_) => (32, MAPPED_BITS),
        IpAddr::V6(_) => (128, 0),
    };
    let len = match prefix {
        None => width,
        Some(digits)
            if (1..=3).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            digits.parse::<u8>().map_err(|_| malformed)?
        }
        Some(_) => return Err(malformed),
    };
    if len > width {
        return Err(malformed);
    }
    let bits = bits(address);
    let len = len.saturating_add(offset);
    if bits & !mask(len) != 0 {
        return Err(PeerListError::HostBits { line });
    }
    Ok((bits, len))
}

/// `address` as 128 bits, an IPv4 address mapped.
fn bits(address: IpAddr) -> u128 {
    match address.to_canonical() {
        IpAddr::V4(v4) => u128::from(v4.to_ipv6_mapped()),
        IpAddr::V6(v6) => u128::from(v6),
    }
}

/// The leading `len` bits set; none for 0.
fn mask(len: u8) -> u128 {
    u128::MAX
        .checked_shl(128_u32.saturating_sub(u32::from(len)))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
