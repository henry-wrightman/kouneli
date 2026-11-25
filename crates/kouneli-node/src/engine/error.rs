//! Why an engine couldn't be made.

use std::fmt;

/// Why an engine couldn't be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NodeError {
    /// The routing settings were out of range.
    Config,
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Config => "the routing settings are out of range",
        })
    }
}

impl std::error::Error for NodeError {}
