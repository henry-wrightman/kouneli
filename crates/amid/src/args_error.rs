//! Why `amid`'s command line was refused (decision register D34, D68).

use std::fmt;

use ami_iface::rnode::ConfigError;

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
    /// `--region amateur`, refused until a radio can identify its station
    /// with a callsign (spec §7, ADR 0015).
    Amateur,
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
            Self::Amateur => f.write_str(
                "--region amateur is refused: amateur use needs a radio that identifies \
                 with the operator's callsign, which none does yet",
            ),
        }
    }
}
