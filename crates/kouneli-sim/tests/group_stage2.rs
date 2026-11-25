//! Group delivery's stage 2 measured against stage 1 on one shared LoRa
//! channel (ADR 0011, ADR 0016, D82, D85), at the radio level: frames of the
//! sizes ADR 0016 works out for a 380-byte proposal, and an 84-byte proof
//! back from each member, without the engines.
//!
//! - Stage 1: one encrypted single packet per member, 483 bytes each.
//! - Stage 2: one packet encrypted with the sender's group key, 467 bytes.
//!
//! Members answer at once, after a random delay spread over a window, or each
//! in a slot of its own, always listening first.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

use core::time::Duration;
use kouneli_sim::{
    Access, Air, AirConfig, AirRadioConfig, Bandwidth, CodingRate, LoraParams, Ppm, RadioId,
    SimInstant, SimRng, SpreadingFactor,
};

const COPY: usize = 483;
const GROUP: usize = 467;
const PROOF: usize = 84;
/// The group packet's tag; a copy's tag is its member's number.
const TO_ALL: u8 = 0xff;
const STEP: Duration = Duration::from_millis(5);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Replies {
    /// Listening first, as soon as the packet is heard.
    Contend,
    /// Listening first, after a random delay over a window of this many
    /// tenths of a slot per member.
    Spread(u32),
    /// Each at its own slot after the packet, listening first.
    Slots,
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    sender_airtime: Duration,
    /// Proofs the sender never heard.
    lost: usize,
    /// Proofs it heard after the reply window and its margin (ADR 0016).
    late: usize,
    /// When the sender heard the last proof it heard.
    last_proof: Duration,
}

fn lora(sf: u8) -> LoraParams {
    let sf = SpreadingFactor::new(sf).unwrap();
    LoraParams::new(sf, Bandwidth::Khz125, CodingRate::Cr4_5)
}

/// A member's slot: room for its proof, the radio's turnaround and a guard.
fn slot(lora: &LoraParams) -> Duration {
    let proof = lora.time_on_air(PROOF + 4).unwrap();
    let turnaround = AirRadioConfig::rnode(1, 1).turnaround;
    [turnaround, Duration::from_millis(20)]
        .into_iter()
        .fold(proof, |sum, d| sum.checked_add(d).unwrap())
}

/// Radio 0 and `members` others, all in range of each other, listening
/// first.
fn channel(lora: LoraParams, members: u8, seed: u64) -> (Air, Vec<RadioId>) {
    let access = Access::ListenFirst {
        slot: Duration::from_millis(25),
        max_backoff_slots: 64,
    };
    let mut air = Air::new(AirConfig { lora, access }, SimRng::new(seed));
    let ids: Vec<RadioId> = (0..=members)
        .map(|_| air.add_radio(AirRadioConfig::rnode(64, 64)).unwrap())
        .collect();
    for (i, a) in ids.iter().enumerate() {
        for b in ids.iter().skip(i).skip(1) {
            assert!(air.set_range(*a, *b, Some(Ppm::ZERO)));
        }
    }
    (air, ids)
}

/// The reply window the sender sets: tenths of a slot per member.
fn window(replies: Replies, lora: &LoraParams, members: u8) -> Duration {
    let tenths = match replies {
        Replies::Spread(tenths) => tenths,
        Replies::Contend | Replies::Slots => 10,
    };
    let slots = slot(lora).checked_mul(u32::from(members)).unwrap();
    slots.checked_mul(tenths).unwrap().checked_div(10).unwrap()
}

/// How long after the window the sender still waits for proofs: the access
/// rule's longest backoff, then one slot.
fn margin(lora: &LoraParams) -> Duration {
    Duration::from_millis(64 * 25)
        .checked_add(slot(lora))
        .unwrap()
}

/// When member `member` of `members` sends its proof for a packet heard at
/// `at`.
fn proof_time(
    replies: Replies,
    lora: &LoraParams,
    (member, members): (u8, u8),
    at: SimInstant,
    rng: &mut SimRng,
) -> SimInstant {
    let slot = slot(lora);
    let wait = match replies {
        Replies::Contend => Duration::ZERO,
        Replies::Spread(_) => {
            let window = window(replies, lora, members);
            Duration::from_nanos(rng.at_most(u64::try_from(window.as_nanos()).unwrap()))
        }
        Replies::Slots => slot
            .checked_mul(u32::from(member).checked_sub(1).unwrap())
            .unwrap(),
    };
    at.checked_add(wait).unwrap()
}

/// Queues each member's proof once its copy or the group packet reaches it.
fn answer(
    air: &mut Air,
    ids: &[RadioId],
    (replies, now): (Replies, SimInstant),
    due: &mut Vec<(u8, SimInstant)>,
    rng: &mut SimRng,
) {
    let lora = air.lora();
    let members = u8::try_from(ids.len().checked_sub(1).unwrap()).unwrap();
    for (member, id) in (1_u8..).zip(&ids[1..]) {
        while let Some(heard) = air.poll(*id, now).unwrap() {
            let mine = heard.frame[0] == TO_ALL || heard.frame[0] == member;
            if heard.from == ids[0] && mine && !due.iter().any(|(m, _)| *m == member) {
                let at = proof_time(replies, &lora, (member, members), heard.at, rng);
                due.push((member, at));
            }
        }
    }
}

/// Sends a proposal from radio 0 to `members` others and runs until
/// `limit`, with each member proving what reached it.
fn run(sf: u8, members: u8, one_transmission: bool, replies: Replies, limit: Duration) -> Outcome {
    run_seeded(sf, members, one_transmission, replies, (limit, 7))
}

/// The sender's deadline for proofs: its packet's end, the window, the
/// margin.
fn deadline(lora: &LoraParams, members: u8, replies: Replies, airtime: Duration) -> Duration {
    let turnaround = AirRadioConfig::rnode(1, 1).turnaround;
    [airtime, window(replies, lora, members), margin(lora)]
        .into_iter()
        .fold(turnaround, |sum, d| sum.checked_add(d).unwrap())
}

/// As [`run`], with the members' random delays drawn from `seed`.
fn run_seeded(
    sf: u8,
    members: u8,
    one_transmission: bool,
    replies: Replies,
    (limit, seed): (Duration, u64),
) -> Outcome {
    let (mut air, ids) = channel(lora(sf), members, seed);
    let mut rng = SimRng::new(seed);
    let start = SimInstant::ZERO;
    if one_transmission {
        air.send_packet(ids[0], start, vec![TO_ALL; GROUP]).unwrap();
    } else {
        for member in 1..=members {
            air.send_packet(ids[0], start, vec![member; COPY]).unwrap();
        }
    }
    // Every member answers once; `sent` marks the proofs gone out.
    let (mut due, mut sent, mut proven) = (Vec::new(), Vec::new(), Vec::new());
    let mut now = start;
    while now.since_start() < limit {
        now = now.checked_add(STEP).unwrap();
        air.advance(now).unwrap();
        answer(&mut air, &ids, (replies, now), &mut due, &mut rng);
        let ready: Vec<u8> = due
            .iter()
            .filter(|(m, at)| *at <= now && !sent.contains(m))
            .map(|(m, _)| *m)
            .collect();
        for member in ready {
            air.send_packet(ids[usize::from(member)], now, vec![member; PROOF])
                .unwrap();
            sent.push(member);
        }
        while let Some(heard) = air.poll(ids[0], now).unwrap() {
            proven.push(heard.at.since_start());
        }
    }
    let sender_airtime = air.stats(ids[0]).unwrap().airtime;
    let deadline = deadline(&lora(sf), members, replies, sender_airtime);
    Outcome {
        sender_airtime,
        late: proven.iter().filter(|at| **at > deadline).count(),
        lost: usize::from(members).checked_sub(proven.len()).unwrap(),
        last_proof: proven.last().copied().unwrap_or_default(),
    }
}

#[test]
fn one_transmission_cuts_the_senders_airtime_by_the_committee_size() {
    for members in [3_u8, 6, 20] {
        let copies = run(7, members, false, Replies::Contend, Duration::from_secs(60));
        let once = run(7, members, true, Replies::Slots, Duration::from_secs(60));
        let ratio = copies.sender_airtime.as_secs_f64() / once.sender_airtime.as_secs_f64();
        assert!(ratio > f64::from(members) * 0.9, "{members}: {ratio}");
    }
}

#[test]
fn proofs_in_slots_all_arrive_where_proofs_sent_at_once_collide() {
    let members = 20;
    let slots = run(7, members, true, Replies::Slots, Duration::from_secs(60));
    assert_eq!(slots.lost, 0, "{slots:?}");
    let contend = run(7, members, true, Replies::Contend, Duration::from_secs(60));
    assert!(contend.lost > 0, "{contend:?}");
}

#[test]
fn slotted_proofs_all_arrive_by_the_deadline() {
    // ADR 0016's recommendation.
    for sf in [7, 10] {
        for seed in 1..=5 {
            let limit = (Duration::from_secs(600), seed);
            let o = run_seeded(sf, 20, true, Replies::Slots, limit);
            assert_eq!((o.lost, o.late), (0, 0), "SF{sf} seed {seed}: {o:?}");
        }
    }
}

/// The figures ADR 0016 quotes. Run with `--ignored --nocapture`.
#[test]
#[ignore = "prints measurements for the ADR"]
fn measurements_for_the_adr() {
    for sf in [7, 10] {
        let limit = Duration::from_secs(600);
        for members in [3_u8, 6, 20] {
            for (once, replies, name) in [
                (false, Replies::Contend, "copies, contending"),
                (true, Replies::Contend, "one, at once"),
                (true, Replies::Spread(15), "one, spread 1.5"),
                (true, Replies::Slots, "one, slots"),
            ] {
                let o = run(sf, members, once, replies, limit);
                eprintln!(
                    "SF{sf} members={members:2} {name:20} sender={:>9.3?} lost={:2} late={:2} last={:>9.3?}",
                    o.sender_airtime, o.lost, o.late, o.last_proof
                );
            }
        }
        let slots: Vec<_> = (1..=10)
            .map(|seed| run_seeded(sf, 20, true, Replies::Slots, (limit, seed)))
            .map(|o| o.lost + o.late)
            .collect();
        eprintln!("SF{sf} slots, 20 members, ten seeds: missed {slots:?}");
        for tenths in [10, 15, 20] {
            let spread: Vec<_> = (1..=10)
                .map(|seed| run_seeded(sf, 20, true, Replies::Spread(tenths), (limit, seed)))
                .collect();
            let missed: Vec<usize> = spread.iter().map(|o| o.lost + o.late).collect();
            let last = spread
                .iter()
                .map(|o| o.last_proof)
                .max()
                .unwrap_or_default();
            let deadline = deadline(
                &lora(sf),
                20,
                Replies::Spread(tenths),
                spread[0].sender_airtime,
            );
            eprintln!(
                "SF{sf} spread {tenths}/10, 20 members, ten seeds: missed {missed:?}, latest {last:.1?}, deadline {deadline:.1?}"
            );
        }
        eprintln!(
            "SF{sf} slot={:?} margin={:?}",
            slot(&lora(sf)),
            margin(&lora(sf))
        );
    }
}
