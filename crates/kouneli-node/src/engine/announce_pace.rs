//! The node's pace for fresh announces (spec §12, ADR 0018 decision 4,
//! D126): a burst of 5 signatures, then one a minute, per identity, as
//! receivers charge routing changes. Every announce the node signs takes
//! from it, but only a change to announce data waits for it. A
//! destination's changes while it waits go out as one announce on every
//! interface, destinations in the order they changed.

use kouneli_route::Millis;
use kouneli_types::InterfaceId;
use kouneli_wire::NameHash;

use super::Engine;

/// Fresh signatures the pace allows at once.
const BURST: u64 = 5;

/// How often the pace allows one more.
const EVERY: Millis = Millis(60_000);

/// A token bucket kept as the time it is next full: each signature moves
/// that a minute later, but never past `BURST` minutes from now, so
/// signatures made while it is empty run up no debt.
#[derive(Debug, Default)]
pub(super) struct Pace {
    full_at: Millis,
}

impl Pace {
    /// The longest the bucket takes to fill from empty.
    const SPAN: u64 = BURST.saturating_mul(EVERY.0);

    /// Whether a signature fits at `now`.
    fn allows(&self, now: Millis) -> bool {
        self.ready_at() <= now
    }

    /// When the next signature fits.
    fn ready_at(&self) -> Millis {
        Millis(
            self.full_at
                .0
                .saturating_sub(Self::SPAN.saturating_sub(EVERY.0)),
        )
    }

    /// Takes a signature at `now`, if there is one to take.
    pub(super) fn spend(&mut self, now: Millis) {
        let next = self.full_at.max(now).saturating_add(EVERY);
        self.full_at = next.min(now.saturating_add(Millis(Self::SPAN)));
    }
}

impl Engine {
    /// Announces each waiting change on every interface, as far as the pace
    /// allows at `now`. With no interface open, the change waits for one:
    /// an interface that opens announces every destination anyway.
    pub(super) fn announce_changes(&mut self, now: Millis) {
        if self.interfaces.is_empty() {
            return;
        }
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        while self.announce_data.pace.allows(now) {
            // Taken before signing, so a failure can't hold up the others.
            let Some(name) = self.announce_data.changed.pop_front() else {
                return;
            };
            self.announce_fresh(NameHash::from_bytes(name), &interfaces, now);
        }
    }

    /// When a waiting change can next go out, or `u64::MAX` if none waits.
    pub(super) fn announce_changes_wake(&self) -> u64 {
        if self.announce_data.changed.is_empty() || self.interfaces.is_empty() {
            return u64::MAX;
        }
        self.announce_data.pace.ready_at().0
    }
}
