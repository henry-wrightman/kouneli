//! Spec §12's values as JavaScript sees them, with no JavaScript in them so
//! they test natively: error kinds as the API vectors write them, classes
//! and delivery states by name, and numbers.

use kouneli_core::{AnnounceDataError, Delivery, GroupError, Priority, SendError};

/// The largest whole number a JavaScript number holds exactly: 2^53 - 1.
const SAFE_MAX: f64 = 9_007_199_254_740_991.0;

/// What an error carries beside its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Extra {
    None,
    /// The bound it met: `max`.
    Max(usize),
    /// The class whose queue was full: `class`.
    Class(Priority),
}

/// An error's kind, as the API vectors write it, and what it carries.
pub(crate) type Kind = (&'static str, Extra);

pub(crate) fn send(error: &SendError) -> Kind {
    match error {
        SendError::PayloadTooLarge { max } => ("payload_too_large", Extra::Max(*max)),
        SendError::NoPath => ("no_path", Extra::None),
        SendError::QueueFull { class } => ("queue_full", Extra::Class(*class)),
        SendError::RateLimited => ("rate_limited", Extra::None),
        SendError::NotPermitted => ("not_permitted", Extra::None),
        SendError::Closed => ("closed", Extra::None),
        SendError::UnknownGroup => ("unknown_group", Extra::None),
        SendError::HoldFull => ("hold_full", Extra::None),
        _ => ("unsupported", Extra::None),
    }
}

pub(crate) fn group(error: &GroupError) -> Kind {
    match error {
        GroupError::Empty => ("empty", Extra::None),
        GroupError::TooManyMembers { max } => ("too_many_members", Extra::Max(*max)),
        GroupError::TooManyGroups { max } => ("too_many_groups", Extra::Max(*max)),
        GroupError::Closed => ("closed", Extra::None),
        _ => ("unsupported", Extra::None),
    }
}

pub(crate) fn announce(error: &AnnounceDataError) -> Kind {
    match error {
        AnnounceDataError::TooLarge { max } => ("too_large", Extra::Max(*max)),
        AnnounceDataError::Reserved => ("reserved", Extra::None),
        AnnounceDataError::ReservedAspect => ("reserved_aspect", Extra::None),
        AnnounceDataError::TooManyAspects => ("too_many_aspects", Extra::None),
        AnnounceDataError::TooManyStreams => ("too_many_streams", Extra::None),
        AnnounceDataError::Closed => ("closed", Extra::None),
        _ => ("unsupported", Extra::None),
    }
}

pub(crate) const fn delivery(state: Delivery) -> &'static str {
    match state {
        Delivery::Pending => "pending",
        Delivery::Delivered => "delivered",
        _ => "unconfirmed",
    }
}

/// The class named `name`, as spec §11 writes it.
pub(crate) fn priority(name: &str) -> Option<Priority> {
    Priority::ALL.into_iter().find(|class| class.name() == name)
}

/// `n` as a whole number from 0 to 2^53 - 1, if it is one.
#[expect(
    clippy::as_conversions,
    reason = "no lossless conversion from f64 exists; `n` is checked whole and in range first"
)]
pub(crate) fn whole(n: f64) -> Option<u64> {
    ((0.0..=SAFE_MAX).contains(&n) && n.fract() == 0.0).then_some(n as u64)
}

/// `n` as a JavaScript number: exact up to 2^53, as counts and times are.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "JavaScript numbers are f64; counts, sizes and times stay far below 2^53"
)]
pub(crate) const fn number(n: u64) -> f64 {
    n as f64
}

#[cfg(test)]
mod tests;
