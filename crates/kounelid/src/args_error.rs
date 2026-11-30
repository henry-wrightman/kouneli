//! Why `kounelid`'s command line was refused (decision register D34, D68,
//! D111).

use std::fmt;

use kouneli_iface::PeerListError;
use kouneli_iface::kiss::KissConfigError;
use kouneli_iface::rnode::ConfigError;
use kouneli_ws::OriginsError;

use crate::cli::REPEAT_MAX;

/// Why the command line was refused.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArgsError {
    /// No command, or one that isn't `run` or `help`.
    Command,
    /// A flag `run` doesn't take.
    Unknown(String),
    /// A flag given without its value.
    Missing(&'static str),
    /// A value that doesn't parse.
    Invalid(&'static str, String),
    /// A repeatable flag given more than [`REPEAT_MAX`] times.
    TooMany(&'static str),
    /// `run` without `--data`, or with it twice.
    Data,
    /// An argument that isn't UTF-8.
    NotUtf8,
    /// A flag given twice.
    Repeated(&'static str),
    /// A radio setting `--rnode` needs, not given.
    RnodeNeeds(&'static str),
    /// A radio setting given without `--rnode`.
    NoRnode(&'static str),
    /// Radio settings the region refuses (spec §7).
    Refused(ConfigError),
    /// A flag given without the one it needs.
    Needs(&'static str, &'static str),
    /// A callsign given without a radio in the amateur region to take it
    /// (spec §7, D106).
    NotAmateur(&'static str),
    /// A setting a KISS TNC needs, not given.
    KissNeeds(&'static str),
    /// A KISS setting given without `--kiss` or `--kiss-tcp`.
    NoKiss(&'static str),
    /// KISS settings the region refuses (spec §7, D104).
    KissRefused(KissConfigError),
    /// Two flags that can't be given together.
    Conflict(&'static str, &'static str),
    /// A gateway origin that isn't one, or too many (ADR 0014, D116).
    Origins(OriginsError),
    /// A `--listen-peers` file with a line that isn't a block, or too many
    /// (ADR 0017, D129).
    PeerList(PeerListError),
    /// Listeners, the gateway and the daemon's own interfaces could need
    /// more interfaces than the node tracks (ADR 0017, D120).
    Interfaces {
        /// The most the configuration could have open at once.
        needed: usize,
        /// How many the node tracks.
        room: usize,
    },
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command => f.write_str("expected `run`, `status`, `send`, `subscribe` or `help`"),
            Self::Unknown(flag) => write!(f, "unknown flag {flag}"),
            Self::Missing(flag) => write!(f, "{flag} needs a value"),
            Self::Invalid(flag, value) => write!(f, "{flag}: can't use {value:?}"),
            Self::TooMany(flag) => write!(f, "{flag} given more than {REPEAT_MAX} times"),
            Self::Data => f.write_str("give --data once"),
            Self::NotUtf8 => f.write_str("arguments must be UTF-8"),
            Self::Repeated(flag) => write!(f, "give {flag} once"),
            Self::RnodeNeeds(flag) => write!(f, "--rnode needs {flag}"),
            Self::NoRnode(flag) => write!(f, "{flag} needs --rnode"),
            Self::Refused(error) => write!(f, "the radio settings: {error}"),
            Self::KissNeeds(flag) => write!(f, "--kiss or --kiss-tcp needs {flag}"),
            Self::NoKiss(flag) => write!(f, "{flag} needs --kiss or --kiss-tcp"),
            Self::KissRefused(error) => write!(f, "the KISS settings: {error}"),
            Self::Conflict(a, b) => write!(f, "{a} and {b} can't both be given"),
            Self::Needs(flag, needed) => write!(f, "{flag} needs {needed}"),
            Self::Origins(error) => write!(f, "--gateway-origin: {error}"),
            Self::PeerList(error) => write!(f, "--listen-peers: {error}"),
            Self::Interfaces { needed, room } => write!(
                f,
                "listeners and interfaces could need {needed} interfaces, and the node tracks \
                 {room}: give fewer --listen, a smaller --listen-connections or \
                 --gateway-connections, or a larger --interfaces"
            ),
            Self::NotAmateur(flag) => write!(
                f,
                "{flag} identifies a radio in the amateur region, and none is"
            ),
        }
    }
}
