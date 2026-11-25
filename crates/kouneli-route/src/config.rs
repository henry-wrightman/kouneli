//! Router limits. A node may lower them but never raise them above the hard
//! caps in `kouneli_types::limits` (decision register D8).

use core::fmt;

use kouneli_types::limits::{
    ANNOUNCE_BANDWIDTH_PPM, ANNOUNCE_CACHE_MAX, ANNOUNCE_QUEUE_MAX, KNOWN_IDENTITIES_MAX,
    PATH_TABLE_MAX,
};
use kouneli_wire::TransportId;

use crate::{AdmissionConfig, Millis};

/// How long a path lasts without a fresh announce: one week, *provisional*.
pub const DEFAULT_PATH_EXPIRY: Millis = Millis(7 * 24 * 60 * 60 * 1000);

/// The longest a configured path expiry may be: thirty days, *provisional*.
pub const MAX_PATH_EXPIRY: Millis = Millis(30 * 24 * 60 * 60 * 1000);

/// How long a relay may wait in a queue before it is dropped: ten minutes,
/// *provisional*.
pub const DEFAULT_RELAY_MAX_AGE: Millis = Millis(10 * 60 * 1000);

/// The longest a configured relay age may be: one hour, *provisional*.
pub const MAX_RELAY_MAX_AGE: Millis = Millis(60 * 60 * 1000);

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
    /// This node's transport ID, if it relays announces for others. `None`
    /// for an end node, which relays nothing.
    pub transport: Option<TransportId>,
    /// Share of each interface's bitrate for relayed announces, in parts per
    /// million, at most [`ANNOUNCE_BANDWIDTH_PPM`] (spec §8: 2%).
    pub announce_share_ppm: u32,
    /// Relayed announces queued per interface, at most [`ANNOUNCE_QUEUE_MAX`].
    pub announce_queue_max: usize,
    /// How long a relay may wait before it is dropped as stale, at most
    /// [`MAX_RELAY_MAX_AGE`].
    pub announce_relay_max_age: Millis,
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
            transport: None,
            announce_share_ppm: ANNOUNCE_BANDWIDTH_PPM,
            announce_queue_max: ANNOUNCE_QUEUE_MAX,
            announce_relay_max_age: DEFAULT_RELAY_MAX_AGE,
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
            || self.announce_share_ppm == 0
            || self.announce_queue_max == 0
            || self.announce_relay_max_age.0 == 0
        {
            return Err(ConfigError::Zero);
        }
        if self.path_table_max > PATH_TABLE_MAX
            || self.known_identities_max > KNOWN_IDENTITIES_MAX
            || self.announce_cache_max > ANNOUNCE_CACHE_MAX
            || self.path_expiry.0 > MAX_PATH_EXPIRY.0
            || self.announce_share_ppm > ANNOUNCE_BANDWIDTH_PPM
            || self.announce_queue_max > ANNOUNCE_QUEUE_MAX
            || self.announce_relay_max_age.0 > MAX_RELAY_MAX_AGE.0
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
