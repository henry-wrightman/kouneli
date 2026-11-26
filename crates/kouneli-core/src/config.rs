//! Inbound stream capacities (spec §12, decision register D8). A node may
//! lower each limit but never raise it.

use std::collections::BTreeMap;

use kouneli_types::Aspect;
use kouneli_types::limits::{INBOUND_STREAM_DEFAULT, INBOUND_TOTAL_BYTES_MAX};

/// How much inbound streams hold: a default per stream, overrides per
/// aspect, and a total in bytes across every stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboundConfig {
    default_capacity: usize,
    total_bytes: usize,
    per_aspect: BTreeMap<Aspect, usize>,
}

impl InboundConfig {
    /// Streams of `default_capacity` messages, holding at most
    /// `total_bytes` between them, each lowered to its D8 maximum.
    #[must_use]
    pub fn new(default_capacity: usize, total_bytes: usize) -> Self {
        Self {
            default_capacity: default_capacity.min(INBOUND_STREAM_DEFAULT),
            total_bytes: total_bytes.min(INBOUND_TOTAL_BYTES_MAX),
            per_aspect: BTreeMap::new(),
        }
    }

    /// The same, with `aspect`'s stream holding `capacity` messages, no
    /// more than the D8 maximum.
    #[must_use]
    pub fn with_capacity(mut self, aspect: Aspect, capacity: usize) -> Self {
        self.per_aspect
            .insert(aspect, capacity.min(INBOUND_STREAM_DEFAULT));
        self
    }

    /// Messages a stream holds unless its aspect says otherwise.
    #[must_use]
    pub const fn default_capacity(&self) -> usize {
        self.default_capacity
    }

    /// Bytes every stream holds between them.
    #[must_use]
    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Messages `aspect`'s stream holds.
    #[must_use]
    pub fn capacity(&self, aspect: &Aspect) -> usize {
        self.per_aspect
            .get(aspect)
            .copied()
            .unwrap_or(self.default_capacity)
    }
}

impl Default for InboundConfig {
    fn default() -> Self {
        Self::new(INBOUND_STREAM_DEFAULT, INBOUND_TOTAL_BYTES_MAX)
    }
}
