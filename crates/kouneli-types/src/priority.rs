//! Priority classes (spec §11).

use core::fmt;

/// A message's priority class, highest first (spec §11).
///
/// The derived ordering follows declaration order, so [`Priority::Control`]
/// sorts first and the *minimum* of a set is its highest class. A max-heap of
/// `Priority` pops the lowest class first. Prefer [`Priority::is_higher_than`]
/// or [`Priority::rank`] where the meaning matters.
///
/// The set of classes is fixed by spec §11, so this enum isn't
/// `#[non_exhaustive]`: adding a class is a spec change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Network control traffic.
    Control,
    /// Consensus messages, such as votes and proposals.
    Consensus,
    /// Payments, such as spends and receipts.
    Payment,
    /// State sync, such as checkpoints and catch-up.
    Sync,
    /// Everything else.
    Bulk,
}

impl Priority {
    /// Every class, from highest to lowest.
    pub const ALL: [Self; 5] = [
        Self::Control,
        Self::Consensus,
        Self::Payment,
        Self::Sync,
        Self::Bulk,
    ];

    /// Position from the top: 0 for [`Priority::Control`], 4 for
    /// [`Priority::Bulk`].
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Control => 0,
            Self::Consensus => 1,
            Self::Payment => 2,
            Self::Sync => 3,
            Self::Bulk => 4,
        }
    }

    /// Whether `self` is a strictly higher class than `other`.
    #[must_use]
    pub const fn is_higher_than(self, other: Self) -> bool {
        self.rank() < other.rank()
    }

    /// The class's name as the spec writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Consensus => "consensus",
            Self::Payment => "payment",
            Self::Sync => "sync",
            Self::Bulk => "bulk",
        }
    }
}

impl fmt::Display for Priority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
