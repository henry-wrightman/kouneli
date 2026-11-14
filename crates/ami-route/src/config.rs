//! Router limits. A node may lower them but never raise them above the hard
//! caps in `ami_types::limits` (decision register D8).

use core::fmt;

use ami_types::limits::{ANNOUNCE_CACHE_MAX, KNOWN_IDENTITIES_MAX, PATH_TABLE_MAX};

use crate::{AdmissionConfig, Millis};

/// How long a path lasts without a fresh announce: one week, *provisional*.
pub const DEFAULT_PATH_EXPIRY: Millis = Millis(7 * 24 * 60 * 60 * 1000);

/// The longest a configured path expiry may be: thirty days, *provisional*.
pub const MAX_PATH_EXPIRY: Millis = Millis(30 * 24 * 60 * 60 * 1000);

/// The router's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouterConfig {
    /// Paths kept, at most [`PATH_TABLE_MAX`].
    pub path_table_max: usize,
    /// Destinations whose keys are remembered, at most [`KNOWN_IDENTITIES_MAX`].
    pub known_identities_max: usize,
    /// Announces remembered for duplicate suppression, at most
    /// [`ANNOUNCE_CACHE_MAX`].
    pub announce_cache_max: usize,
    /// How long a path lasts without a fresh announce, at most
    /// [`MAX_PATH_EXPIRY`].
    pub path_expiry: Millis,
    /// Verification budgets and rate limits.
    pub admission: AdmissionConfig,
}

/// Why a configuration was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    /// A limit or the expiry is zero.
    Zero,
    /// A limit is above its hard cap.
    AboveHardCap,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            path_table_max: PATH_TABLE_MAX,
            known_identities_max: KNOWN_IDENTITIES_MAX,
            announce_cache_max: ANNOUNCE_CACHE_MAX,
            path_expiry: DEFAULT_PATH_EXPIRY,
            admission: AdmissionConfig::default(),
        }
    }
}

impl RouterConfig {
    /// Checks every limit against zero and its hard cap.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Zero`] or [`ConfigError::AboveHardCap`].
    pub const fn validate(&self) -> Result<(), ConfigError> {
        if self.path_table_max == 0
            || self.known_identities_max == 0
            || self.announce_cache_max == 0
            || self.path_expiry.0 == 0
        {
            return Err(ConfigError::Zero);
        }
        if self.path_table_max > PATH_TABLE_MAX
            || self.known_identities_max > KNOWN_IDENTITIES_MAX
            || self.announce_cache_max > ANNOUNCE_CACHE_MAX
            || self.path_expiry.0 > MAX_PATH_EXPIRY.0
        {
            return Err(ConfigError::AboveHardCap);
        }
        self.admission.validate()
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Zero => "a router limit or the path expiry is zero",
            Self::AboveHardCap => "a router limit is above its hard cap",
        })
    }
}

impl std::error::Error for ConfigError {}
