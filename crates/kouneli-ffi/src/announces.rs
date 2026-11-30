//! Spec §12's announce data as UniFFI types (ADR 0018): why data or a
//! stream was refused, and a stream of the announces heard for an aspect.

use std::fmt;

use kouneli_core::{AnnounceDataError, Announces, HeardAnnounce};

/// Why `set_announce_data` or `announces` failed: spec §12's
/// `AnnounceDataError`, and an aspect name that isn't valid.
#[derive(Debug, PartialEq, Eq, uniffi::Error)]
#[non_exhaustive]
pub enum KouneliAnnounceDataError {
    TooLarge {
        max: u64,
    },
    Reserved,
    ReservedAspect,
    TooManyAspects,
    TooManyStreams,
    Closed,
    Unsupported,
    /// The aspect isn't a valid name.
    InvalidAspect,
}

impl fmt::Display for KouneliAnnounceDataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for KouneliAnnounceDataError {}

impl From<AnnounceDataError> for KouneliAnnounceDataError {
    fn from(error: AnnounceDataError) -> Self {
        match error {
            AnnounceDataError::TooLarge { max } => Self::TooLarge {
                max: u64::try_from(max).unwrap_or(u64::MAX),
            },
            AnnounceDataError::Reserved => Self::Reserved,
            AnnounceDataError::ReservedAspect => Self::ReservedAspect,
            AnnounceDataError::TooManyAspects => Self::TooManyAspects,
            AnnounceDataError::TooManyStreams => Self::TooManyStreams,
            AnnounceDataError::Closed => Self::Closed,
            // Unsupported, and any case added later, which is a §12 change.
            _ => Self::Unsupported,
        }
    }
}

/// An announce heard from another node (spec §12's `HeardAnnounce`).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KouneliHeardAnnounce {
    /// The destination announced: 16 bytes.
    pub destination: Vec<u8>,
    /// The identity whose key signed it: 16 bytes.
    pub identity: Vec<u8>,
    /// When it was made, in Unix seconds, signed.
    pub emission_time: u64,
    /// The application's bytes, which Kouneli checked only were signed.
    pub data: Vec<u8>,
}

impl From<HeardAnnounce> for KouneliHeardAnnounce {
    fn from(heard: HeardAnnounce) -> Self {
        Self {
            destination: heard.destination.as_bytes().to_vec(),
            identity: heard.identity.as_bytes().to_vec(),
            emission_time: heard.emission_time,
            data: heard.data.to_vec(),
        }
    }
}

/// A bounded stream of the announces heard for one aspect.
#[derive(uniffi::Object)]
pub struct KouneliAnnounces(pub(crate) Announces);

#[uniffi::export]
impl KouneliAnnounces {
    /// The next announce, if one is queued; never waits.
    pub fn try_recv(&self) -> Option<KouneliHeardAnnounce> {
        self.0.try_recv().map(KouneliHeardAnnounce::from)
    }

    /// Waits for the next announce; `None` once the node has stopped and
    /// the stream is empty.
    pub async fn recv(&self) -> Option<KouneliHeardAnnounce> {
        self.0.recv().await.map(KouneliHeardAnnounce::from)
    }

    /// How many announces are queued.
    pub fn queued(&self) -> u64 {
        u64::try_from(self.0.len()).unwrap_or(u64::MAX)
    }

    /// How many announces the stream has dropped because it was full.
    pub fn dropped(&self) -> u64 {
        self.0.dropped()
    }
}
