//! Weighted shares for the priority classes (spec §11, invariant PRIO-2,
//! decision register D70): on each interface, `control` is sent first, and
//! the other classes share its sending by weight, `consensus` 8, `payment`
//! 4, `sync` 2 and `bulk` 1, counted in bytes.
//!
//! Each class has byte credit. The highest class whose credit covers its
//! next frame sends it. When none can, every class is refilled by its
//! weight times one largest packet, so under sustained load each class
//! sends its weighted share per round. A class with nothing waiting banks
//! at most one round's credit, so a frame arriving in an idle higher class,
//! such as a vote, goes at once rather than waiting for a lower class to
//! spend its credit, and keeps no more than its share once it stays busy.
//! An interface with nothing weighted waiting forgets its credit (the
//! caller does that), so after an idle spell the next frames start a fresh
//! round, highest class first.

use std::collections::BTreeMap;

use kouneli_types::InterfaceId;
use kouneli_types::limits::MTU;

/// The weights of `consensus`, `payment`, `sync` and `bulk`, in that order:
/// ranks 1 to 4.
pub(crate) const WEIGHTS: [usize; 4] = [8, 4, 2, 1];

/// Credit per unit of weight per round: one largest packet, so after a
/// refill every class with a frame waiting can send it.
const QUANTUM: usize = MTU;

/// Each interface's credit per weighted class, in bytes.
#[derive(Debug, Default)]
pub(crate) struct ClassShares {
    credit: BTreeMap<InterfaceId, [usize; 4]>,
}

impl ClassShares {
    /// Which weighted class sends next on `interface`, as an index into
    /// [`WEIGHTS`], given the length of the next frame each class has
    /// waiting for it, if any. Picking it spends its credit: the caller
    /// sends that class's next frame.
    pub(crate) fn pick(
        &mut self,
        interface: InterfaceId,
        waiting: [Option<usize>; 4],
    ) -> Option<usize> {
        if waiting.iter().all(Option::is_none) {
            return None;
        }
        let credit = self.credit.entry(interface).or_default();
        for _ in 0..2 {
            let ready = (0..WEIGHTS.len()).find_map(|class| {
                let len = waiting.get(class).copied().flatten()?;
                (*credit.get(class)? >= len).then_some((class, len))
            });
            if let Some((class, len)) = ready
                && let Some(left) = credit.get_mut(class)
            {
                *left = left.saturating_sub(len);
                return Some(class);
            }
            refill(credit, &waiting);
        }
        // Not reached while every frame is at most MTU, as receiving and
        // sending enforce: after a refill every waiting class can send.
        waiting.iter().position(Option::is_some)
    }

    /// Forgets `interface`'s credit, when it closes.
    pub(crate) fn forget(&mut self, interface: InterfaceId) {
        self.credit.remove(&interface);
    }
}

/// A new round: each class gets its weight in credit. One with a frame
/// waiting keeps what it had left, less than that frame; one with nothing
/// waiting banks at most a round's worth.
fn refill(credit: &mut [usize; 4], waiting: &[Option<usize>; 4]) {
    for ((left, weight), next) in credit.iter_mut().zip(WEIGHTS).zip(waiting) {
        let round = QUANTUM.saturating_mul(weight);
        *left = match next {
            Some(_) => left.saturating_add(round),
            None => left.saturating_add(round).min(round),
        };
    }
}

#[cfg(test)]
mod tests {
    use kouneli_types::limits::MTU;
    use kouneli_types::{InterfaceId, Priority};

    use super::WEIGHTS;
    use crate::outbound::Outbound;

    const LINK: InterfaceId = InterfaceId::new(1);
    const WEIGHTED: [Priority; 4] = [
        Priority::Consensus,
        Priority::Payment,
        Priority::Sync,
        Priority::Bulk,
    ];

    /// A frame of `len` bytes, its first byte naming its class.
    fn frame(class: Priority, len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        bytes[0] = class.rank();
        bytes
    }

    /// Takes `frames` frames, topping up each class in `busy` after every
    /// one so they all stay waiting, with lengths from `length`. Returns the
    /// class rank and length of each frame sent.
    fn send(
        outbound: &mut Outbound,
        busy: &[Priority],
        frames: usize,
        length: impl Fn(usize) -> usize,
    ) -> Vec<(u8, usize)> {
        let mut n: usize = 0;
        for class in busy {
            for _ in 0..64 {
                n = n.saturating_add(1);
                assert!(outbound.push(*class, (LINK, frame(*class, length(n)))));
            }
        }
        (0..frames)
            .map(|_| {
                let (_, bytes) = outbound.pop_where(|_| true).unwrap();
                let rank = bytes[0];
                n = n.saturating_add(1);
                let class = Priority::ALL[usize::from(rank)];
                assert!(outbound.push(class, (LINK, frame(class, length(n)))));
                (rank, bytes.len())
            })
            .collect()
    }

    /// Bytes each weighted class sent in `sent`.
    fn bytes(sent: &[(u8, usize)]) -> [usize; 4] {
        let mut by_class = [0_usize; 4];
        for (rank, len) in sent {
            let at = usize::from(*rank).saturating_sub(1);
            by_class[at] = by_class[at].saturating_add(*len);
        }
        by_class
    }

    #[test]
    fn prio_2_every_busy_class_gets_its_share_of_an_interface() {
        let mut outbound = Outbound::default();
        // Lengths from 20 to 500 bytes, varying.
        let length = |n: usize| {
            let spread = n.wrapping_mul(7_919).checked_rem(MTU.saturating_sub(19));
            spread.unwrap_or(0).saturating_add(20)
        };
        let sent = send(&mut outbound, &WEIGHTED, 3_000, length);
        let weights: usize = WEIGHTS.iter().sum();
        // Over every window of 200 frames, each class gets its weighted
        // share, short by about one round's credit and one frame: credit
        // is granted a round at a time, and a frame may wait for the next.
        for window in sent.windows(200) {
            let window_bytes: usize = window.iter().map(|(_, len)| len).sum();
            for (class, got) in bytes(window).into_iter().enumerate() {
                let fair = window_bytes
                    .saturating_mul(WEIGHTS[class])
                    .checked_div(weights)
                    .unwrap_or(0);
                let slack = WEIGHTS[class].saturating_add(1).saturating_mul(MTU);
                assert!(
                    got.saturating_add(slack) >= fair,
                    "class {class}: {got} of {fair}"
                );
            }
        }
    }

    #[test]
    fn prio_2_a_class_with_nothing_waiting_leaves_its_share_to_the_others() {
        let mut outbound = Outbound::default();
        // Only consensus and bulk: 8 to 1, in frames of one size.
        let sent = send(
            &mut outbound,
            &[Priority::Consensus, Priority::Bulk],
            900,
            |_| 100,
        );
        let got = bytes(&sent);
        assert_eq!(got[0], 80_000);
        assert_eq!(got[3], 10_000);
        // Sync alone sends everything.
        let mut alone = Outbound::default();
        let sent = send(&mut alone, &[Priority::Sync], 100, |_| 100);
        assert!(sent.iter().all(|(rank, _)| *rank == Priority::Sync.rank()));
    }

    #[test]
    fn prio_2_control_is_always_sent_first() {
        let mut outbound = Outbound::default();
        send(&mut outbound, &WEIGHTED, 10, |_| 100);
        for _ in 0..20 {
            assert!(outbound.push(Priority::Control, (LINK, frame(Priority::Control, 60))));
            let (_, bytes) = outbound.pop_where(|_| true).unwrap();
            assert_eq!(bytes[0], Priority::Control.rank());
        }
    }

    #[test]
    fn a_frame_in_an_idle_higher_class_goes_next() {
        let mut outbound = Outbound::default();
        // Bulk alone, sending steadily, partway through its credit: 27
        // frames of 100 leave it 300 of a 500 round.
        send(&mut outbound, &[Priority::Bulk], 27, |_| 100);
        // A vote arrives: it goes at once, not after bulk's credit.
        assert!(outbound.push(Priority::Consensus, (LINK, frame(Priority::Consensus, 120))));
        let (_, next) = outbound.pop_where(|_| true).unwrap();
        assert_eq!(next[0], Priority::Consensus.rank());
    }

    #[test]
    fn an_idle_class_banks_at_most_one_round() {
        let mut outbound = Outbound::default();
        // Bulk alone for 20 rounds, while consensus has nothing waiting.
        send(&mut outbound, &[Priority::Bulk], 100, |_| 100);
        for _ in 0..200 {
            assert!(outbound.push(Priority::Consensus, (LINK, frame(Priority::Consensus, 100))));
        }
        // Consensus sends its one banked round (40 frames of 100) and this
        // round's share (40 more), then bulk has its turn; banking all 20
        // rounds would have let consensus send every one first.
        let before_bulk = (0..200)
            .map(|_| outbound.pop_where(|_| true).unwrap().1[0])
            .take_while(|rank| *rank == Priority::Consensus.rank())
            .count();
        assert_eq!(before_bulk, 80);
    }

    #[test]
    fn each_interface_keeps_its_own_credit() {
        let mut outbound = Outbound::default();
        outbound.set_shared(true);
        let other = InterfaceId::new(2);
        for _ in 0..41 {
            assert!(outbound.push(
                Priority::Consensus,
                (other, frame(Priority::Consensus, 100))
            ));
        }
        assert!(outbound.push(Priority::Payment, (other, frame(Priority::Payment, 100))));
        // The other interface spends its consensus round: 40 frames.
        for _ in 0..40 {
            let (_, sent) = outbound.pop_where(|id| id == other).unwrap();
            assert_eq!(sent[0], Priority::Consensus.rank());
        }
        // This interface's credit is its own, so it starts with consensus.
        for class in [Priority::Consensus, Priority::Payment] {
            assert!(outbound.push(class, (LINK, frame(class, 100))));
        }
        let (_, first) = outbound.pop_where(|id| id == LINK).unwrap();
        assert_eq!(first[0], Priority::Consensus.rank());
        // Closing the other interface forgets its spent credit: opened
        // again, it starts with consensus too, not payment.
        outbound.forget(other);
        for class in [Priority::Consensus, Priority::Payment] {
            assert!(outbound.push(class, (other, frame(class, 100))));
        }
        let (_, first) = outbound.pop_where(|id| id == other).unwrap();
        assert_eq!(first[0], Priority::Consensus.rank());
    }

    #[test]
    fn an_idle_interface_starts_a_fresh_round() {
        let mut outbound = Outbound::default();
        // A burst spends consensus's round, then bulk sends and the queues
        // empty.
        for _ in 0..8 {
            assert!(outbound.push(Priority::Consensus, (LINK, frame(Priority::Consensus, 500))));
        }
        assert!(outbound.push(Priority::Bulk, (LINK, frame(Priority::Bulk, 100))));
        while outbound.pop_where(|_| true).is_some() {}
        // Later a vote arrives with lower classes waiting: it goes first.
        for class in [Priority::Payment, Priority::Sync, Priority::Bulk] {
            assert!(outbound.push(class, (LINK, frame(class, 100))));
        }
        assert!(outbound.push(Priority::Consensus, (LINK, frame(Priority::Consensus, 300))));
        let (_, first) = outbound.pop_where(|_| true).unwrap();
        assert_eq!(first[0], Priority::Consensus.rank());
    }
}
