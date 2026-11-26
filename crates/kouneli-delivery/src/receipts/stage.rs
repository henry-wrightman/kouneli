//! How far a single packet awaiting its proof has got, and when its wait
//! ends (D61, D97).

use kouneli_crypto::SHA256_LEN;
use kouneli_route::Millis;
use kouneli_types::{InterfaceId, ReceiptResolver};
use kouneli_wire::IdentityPublic;

use super::QUEUE_WAIT_MAX;

/// How far an awaited packet has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    /// In the queue.
    Queued,
    /// Handed `at` then to `interface`'s driver, which reports when each
    /// frame ends on the air. `ended` is when this node's frames there last
    /// ended while the proof was awaited, from the packet's own report on;
    /// `wait` is the proof wait from then.
    OnAir {
        interface: InterfaceId,
        at: Millis,
        wait: Millis,
        ended: Option<Millis>,
    },
    /// Its proof is awaited until then.
    Until(Millis),
}

impl Stage {
    /// A packet's stage once it left at `now`, its proof awaited for
    /// `wait`: from now, or, handed to `reports`' driver, from its report.
    pub(super) fn left(reports: Option<InterfaceId>, now: Millis, wait: Millis) -> Self {
        reports.map_or(Self::Until(now.saturating_add(wait)), |interface| {
            Self::OnAir {
                interface,
                at: now,
                wait,
                ended: None,
            }
        })
    }

    /// Its stage once `interface` reports the packet ended on the air at
    /// `ended`, if it awaited that report there.
    pub(super) fn reported(self, interface: InterfaceId, ended: Millis) -> Option<Self> {
        match self {
            Self::OnAir {
                interface: on,
                at,
                wait,
                ended: None,
            } if on == interface => Some(Self::OnAir {
                interface,
                at,
                wait,
                ended: Some(ended),
            }),
            _ => None,
        }
    }

    /// Its stage once `interface` closed, no more reports coming from it:
    /// one handed there waits from its last report, or else from its
    /// handover, as one sent elsewhere does.
    pub(super) fn closed(self, interface: InterfaceId) -> Self {
        match self {
            Self::OnAir {
                interface: on,
                at,
                wait,
                ended,
            } if on == interface => Self::Until(on_air_until(at, wait, ended.or(Some(at)))),
            _ => self,
        }
    }
}

/// When the wait of a packet handed `at` then ends: `wait` after its
/// interface's frames last `ended`, which counts as no earlier than the
/// handover, and no later than a queue limit after it, as for a packet still
/// unreported.
fn on_air_until(at: Millis, wait: Millis, ended: Option<Millis>) -> Millis {
    let latest = at.saturating_add(QUEUE_WAIT_MAX);
    let ended = ended.map_or(latest, |ended| ended.max(at).min(latest));
    ended.saturating_add(wait)
}

#[derive(Debug)]
pub(super) struct Awaiting {
    pub(super) hash: [u8; SHA256_LEN],
    pub(super) signer: IdentityPublic,
    /// When it was queued.
    pub(super) queued: Millis,
    pub(super) stage: Stage,
    /// Settles the send's receipt; dropped unresolved, it is unconfirmed.
    pub(super) resolver: ReceiptResolver,
}

impl Awaiting {
    /// When the wait runs out: the queue limit after it was queued while it
    /// hasn't left, and otherwise its proof wait after it left or after its
    /// interface's frames last ended.
    pub(super) fn deadline(&self) -> Millis {
        match self.stage {
            Stage::Queued => self.queued.saturating_add(QUEUE_WAIT_MAX),
            Stage::OnAir {
                at, wait, ended, ..
            } => on_air_until(at, wait, ended),
            Stage::Until(until) => until,
        }
    }

    pub(super) fn is_live(&self, now: Millis) -> bool {
        now < self.deadline()
    }

    /// Counts its wait from `ended` too, if this node's frame on `interface`
    /// ended then, after its own, while the wait still ran.
    pub(super) fn extend(&mut self, interface: InterfaceId, ended: Millis) {
        let live = self.is_live(ended);
        if let Stage::OnAir {
            interface: on,
            ended: Some(last),
            ..
        } = &mut self.stage
            && *on == interface
            && live
        {
            *last = (*last).max(ended);
        }
    }
}

/// How many awaited packets haven't left, and how many await their air
/// report: frames are hashed only while one of them could match.
#[derive(Debug, Default)]
pub(super) struct Pending {
    pub(super) queued: usize,
    pub(super) unaired: usize,
}

impl Pending {
    pub(super) fn of<'a>(awaiting: impl Iterator<Item = &'a Awaiting>) -> Self {
        let mut pending = Self::default();
        for awaiting in awaiting {
            pending.add(awaiting.stage);
        }
        pending
    }

    const fn count(&mut self, stage: Stage) -> Option<&mut usize> {
        match stage {
            Stage::Queued => Some(&mut self.queued),
            Stage::OnAir { ended: None, .. } => Some(&mut self.unaired),
            Stage::OnAir { ended: Some(_), .. } | Stage::Until(_) => None,
        }
    }

    pub(super) fn add(&mut self, stage: Stage) {
        if let Some(count) = self.count(stage) {
            *count = count.saturating_add(1);
        }
    }

    pub(super) fn remove(&mut self, stage: Stage) {
        if let Some(count) = self.count(stage) {
            *count = count.saturating_sub(1);
        }
    }
}
