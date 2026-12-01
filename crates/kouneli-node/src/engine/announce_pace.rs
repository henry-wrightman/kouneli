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

/// Fresh signatures announce data's pace allows at once.
const BURST: u64 = 5;

/// How often, in milliseconds, announce data's pace allows one more.
const EVERY: u64 = 60_000;

/// Fresh announces interfaces that open may sign at once, after which they
/// may sign one a second. Past that, an interface that opens gets the
/// announce signed last (D133).
pub const OPEN_ANNOUNCE_BURST: u64 = 60;

/// The pace of fresh announces made for announce data's changes (D126).
pub(super) type DataPace = Pace<BURST, EVERY>;

/// The pace of fresh announces made for interfaces that open (D133).
pub(super) type OpenPace = Pace<OPEN_ANNOUNCE_BURST, 1_000>;

/// A token bucket of `BURST` signatures, one more every `EVERY`
/// milliseconds, kept as the time it is next full: each signature moves
/// that `EVERY` later, but never past `BURST` periods from now, so
/// signatures made while it is empty run up no debt.
#[derive(Debug, Default)]
pub(super) struct Pace<const BURST: u64, const EVERY: u64> {
    full_at: Millis,
}

impl<const BURST: u64, const EVERY: u64> Pace<BURST, EVERY> {
    /// The longest the bucket takes to fill from empty.
    const SPAN: u64 = BURST.saturating_mul(EVERY);

    /// Whether a signature fits at `now`.
    pub(super) fn allows(&self, now: Millis) -> bool {
        self.ready_at() <= now
    }

    /// When the next signature fits.
    fn ready_at(&self) -> Millis {
        Millis(
            self.full_at
                .0
                .saturating_sub(Self::SPAN.saturating_sub(EVERY)),
        )
    }

    /// Takes a signature at `now`, if there is one to take.
    pub(super) fn spend(&mut self, now: Millis) {
        let next = self.full_at.max(now).saturating_add(Millis(EVERY));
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
