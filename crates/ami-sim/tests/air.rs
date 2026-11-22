//! A shared LoRa channel (decision register D82; Phase 3 item 11): one
//! transmission reaches every radio in range, frames that overlap at a
//! receiver are both lost, and a radio starts as soon as its access rule lets
//! it, not when frames still queued elsewhere have gone (RADIO-1, RES-1).

// Marks the helpers below as test code, so Clippy lets them unwrap and index.
#![cfg(test)]

use ami_sim::{
    Access, Air, AirConfig, AirError, AirRadioConfig, AirStats, Bandwidth, CodingRate,
    DutyCycleLimit, LoraParams, MAX_RADIOS, Ppm, RadioId, SendError, SimInstant, SimRng,
    SpreadingFactor,
};
use core::time::Duration;

const FRAME: usize = 20;

fn at_ms(ms: u64) -> SimInstant {
    SimInstant::from_start(Duration::from_millis(ms))
}

fn lora() -> LoraParams {
    let sf = SpreadingFactor::new(7).unwrap();
    LoraParams::new(sf, Bandwidth::Khz125, CodingRate::Cr4_5)
}

/// How long one test frame is on the air.
fn airtime() -> Duration {
    lora().time_on_air(FRAME).unwrap()
}

fn after(frames: u32) -> SimInstant {
    SimInstant::from_start(airtime().checked_mul(frames).unwrap())
}

const LISTEN: Access = Access::ListenFirst {
    slot: Duration::from_millis(20),
    max_backoff_slots: 0,
};

fn air(access: Access, seed: u64) -> Air {
    Air::new(
        AirConfig {
            lora: lora(),
            access,
        },
        SimRng::new(seed),
    )
}

fn radios(air: &mut Air, n: usize) -> Vec<RadioId> {
    let config = AirRadioConfig::new(8, 8);
    (0..n).map(|_| air.add_radio(config).unwrap()).collect()
}

/// Puts every pair of `ids` in range of each other, with no loss.
fn mesh(air: &mut Air, ids: &[RadioId]) {
    for a in ids {
        for b in ids {
            if a != b {
                assert!(air.set_range(*a, *b, Some(Ppm::ZERO)));
            }
        }
    }
}

fn send(air: &mut Air, from: RadioId, ms: u64, tag: u8) {
    air.send(from, at_ms(ms), vec![tag; FRAME]).unwrap();
}

/// Every frame `rx` has heard by `now`, as (sender, first byte, when).
fn heard(air: &mut Air, rx: RadioId, now: SimInstant) -> Vec<(RadioId, u8, SimInstant)> {
    air.advance(now).unwrap();
    let mut out = Vec::new();
    while let Some(h) = air.poll(rx, now).unwrap() {
        out.push((h.from, h.frame[0], h.at));
    }
    out
}

fn stats(air: &Air, id: RadioId) -> AirStats {
    air.stats(id).unwrap()
}

#[test]
fn one_transmission_reaches_every_radio_in_range() {
    let mut air = air(Access::Aloha, 1);
    let ids = radios(&mut air, 4);
    let [a, b, c, d] = ids[..] else { panic!() };
    mesh(&mut air, &[a, b, c]);
    send(&mut air, a, 0, 7);
    let end = after(1);
    assert_eq!(heard(&mut air, b, end), vec![(a, 7, end)]);
    assert_eq!(heard(&mut air, c, end), vec![(a, 7, end)]);
    assert_eq!(heard(&mut air, d, end), vec![]);
    assert_eq!(stats(&air, a).transmitted, 1);
    assert_eq!(stats(&air, a).airtime, airtime());
}

#[test]
fn frames_that_overlap_at_a_receiver_are_both_lost() {
    // a and c can't hear each other, so listening first doesn't help: the
    // hidden-terminal case.
    let mut air = air(LISTEN, 1);
    let ids = radios(&mut air, 3);
    let [a, b, c] = ids[..] else { panic!() };
    assert!(air.set_range(a, b, Some(Ppm::ZERO)));
    assert!(air.set_range(c, b, Some(Ppm::ZERO)));
    send(&mut air, a, 0, 1);
    send(&mut air, c, 10, 2);
    assert_eq!(heard(&mut air, b, after(2)), vec![]);
    assert_eq!(stats(&air, b).collided, 2);
    assert_eq!(stats(&air, a).deferred + stats(&air, c).deferred, 0);
}

#[test]
fn listening_first_waits_for_a_frame_on_the_air() {
    let mut air = air(LISTEN, 1);
    let ids = radios(&mut air, 3);
    let [a, b, c] = ids[..] else { panic!() };
    mesh(&mut air, &ids);
    send(&mut air, a, 0, 1);
    send(&mut air, b, 10, 2);
    let got = heard(&mut air, c, after(3));
    assert_eq!(got, vec![(a, 1, after(1)), (b, 2, after(2))]);
    assert_eq!(stats(&air, b).deferred, 1);
    assert_eq!(stats(&air, c).collided, 0);
}

#[test]
fn without_listening_the_same_frames_collide() {
    let mut air = air(Access::Aloha, 1);
    let ids = radios(&mut air, 3);
    let [a, b, c] = ids[..] else { panic!() };
    mesh(&mut air, &ids);
    send(&mut air, a, 0, 1);
    send(&mut air, b, 10, 2);
    assert_eq!(heard(&mut air, c, after(3)), vec![]);
    assert_eq!(stats(&air, c).collided, 2);
}

#[test]
fn frames_that_start_together_collide_even_when_listening_first() {
    let mut air = air(LISTEN, 1);
    let ids = radios(&mut air, 3);
    let [a, b, c] = ids[..] else { panic!() };
    mesh(&mut air, &ids);
    send(&mut air, a, 0, 1);
    send(&mut air, b, 0, 2);
    assert_eq!(heard(&mut air, c, after(2)), vec![]);
    assert_eq!(stats(&air, c).collided, 2);
}

#[test]
fn a_transmitting_radio_misses_what_arrives_meanwhile() {
    let mut air = air(Access::Aloha, 1);
    let ids = radios(&mut air, 2);
    let [a, b] = ids[..] else { panic!() };
    mesh(&mut air, &ids);
    send(&mut air, a, 0, 1);
    // b starts while a's frame is reaching it: each misses the other's.
    send(&mut air, b, 10, 2);
    assert_eq!(heard(&mut air, a, after(2)), vec![]);
    assert_eq!(heard(&mut air, b, after(2)), vec![]);
    assert_eq!(stats(&air, a).missed_while_transmitting, 1);
    assert_eq!(stats(&air, b).missed_while_transmitting, 1);
}

#[test]
fn a_radio_does_not_wait_for_frames_queued_elsewhere() {
    // b waits out x's frame and then a long backoff. a hears b but not x,
    // so the channel is clear at a, and a starts at once rather than
    // waiting for b's frame.
    let access = Access::ListenFirst {
        slot: Duration::from_millis(20),
        max_backoff_slots: 1_000,
    };
    let mut air = air(access, 1);
    let ids = radios(&mut air, 4);
    let [x, b, a, c] = ids[..] else { panic!() };
    for (one, other) in [(x, b), (b, a), (a, c)] {
        assert!(air.set_range(one, other, Some(Ppm::ZERO)));
    }
    send(&mut air, x, 0, 1);
    send(&mut air, b, 10, 2);
    let start = after(1).checked_add(Duration::from_millis(1)).unwrap();
    air.send(a, start, vec![9; FRAME]).unwrap();
    let end = start.checked_add(airtime()).unwrap();
    assert_eq!(heard(&mut air, c, end), vec![(a, 9, end)]);
    assert_eq!(stats(&air, a).deferred, 0);
    assert_eq!(stats(&air, b).deferred, 1);
}

#[test]
fn a_listening_radio_starts_at_once_on_a_clear_channel() {
    let access = Access::ListenFirst {
        slot: Duration::from_millis(20),
        max_backoff_slots: 64,
    };
    let mut air = air(access, 1);
    let ids = radios(&mut air, 2);
    let [a, b] = ids[..] else { panic!() };
    mesh(&mut air, &ids);
    send(&mut air, a, 5, 1);
    let end = at_ms(5).checked_add(airtime()).unwrap();
    assert_eq!(heard(&mut air, b, end), vec![(a, 1, end)]);
    assert_eq!(stats(&air, a).deferred, 0);
}

#[test]
fn a_faded_frame_still_collides() {
    let mut air = air(Access::Aloha, 1);
    let ids = radios(&mut air, 3);
    let [a, b, c] = ids[..] else { panic!() };
    assert!(air.set_range(a, b, Some(Ppm::new(1_000_000).unwrap())));
    assert!(air.set_range(c, b, Some(Ppm::ZERO)));
    send(&mut air, a, 0, 1);
    send(&mut air, c, 10, 2);
    assert_eq!(heard(&mut air, b, after(2)), vec![]);
    assert_eq!(stats(&air, b).collided, 2);
    assert_eq!(stats(&air, b).lost, 0);
}

#[test]
fn backoff_spreads_radios_that_waited_for_the_same_frame() {
    let spread = Access::ListenFirst {
        slot: Duration::from_millis(20),
        max_backoff_slots: 64,
    };
    let answers = |access, seed| {
        let mut air = air(access, seed);
        let ids = radios(&mut air, 9);
        mesh(&mut air, &ids);
        send(&mut air, ids[0], 0, 0);
        for (tag, id) in (1..).zip(&ids[1..]) {
            send(&mut air, *id, 10, tag);
        }
        let got = heard(&mut air, ids[0], after(200));
        got.len()
    };
    // Eight members answer one frame: without backoff they all start as it
    // ends and collide; with it most get through, whatever the seed.
    for seed in 1..=8 {
        assert_eq!(answers(LISTEN, seed), 0);
        assert!(answers(spread, seed) >= 6);
    }
}

#[test]
fn loss_drops_a_frame_at_one_receiver_only() {
    let mut air = air(Access::Aloha, 1);
    let ids = radios(&mut air, 3);
    let [a, b, c] = ids[..] else { panic!() };
    assert!(air.set_range(a, b, Some(Ppm::new(1_000_000).unwrap())));
    assert!(air.set_range(a, c, Some(Ppm::ZERO)));
    send(&mut air, a, 0, 1);
    assert_eq!(heard(&mut air, b, after(1)), vec![]);
    assert_eq!(heard(&mut air, c, after(1)), vec![(a, 1, after(1))]);
    assert_eq!(stats(&air, b).lost, 1);
}

#[test]
fn queues_and_inboxes_are_bounded() {
    let mut air = air(Access::Aloha, 1);
    let a = air.add_radio(AirRadioConfig::new(2, 1)).unwrap();
    let b = air.add_radio(AirRadioConfig::new(2, 1)).unwrap();
    mesh(&mut air, &[a, b]);
    send(&mut air, a, 0, 1);
    send(&mut air, a, 0, 2);
    let refused = air.send(a, at_ms(0), vec![3; FRAME]);
    assert_eq!(refused, Err(AirError::Send(SendError::TxQueueFull)));
    assert_eq!(stats(&air, a).queue_full, 1);
    assert_eq!(heard(&mut air, b, after(3)), vec![(a, 1, after(1))]);
    assert_eq!(stats(&air, b).inbox_full, 1);
}

#[test]
fn the_duty_cycle_refuses_frames_over_budget() {
    let mut air = air(Access::Aloha, 1);
    let mut config = AirRadioConfig::new(4, 4);
    config.duty_cycle = Some(DutyCycleLimit {
        window: Duration::from_secs(3_600),
        max_share: Ppm::new(20).unwrap(),
        history_capacity: 16,
    });
    let a = air.add_radio(config).unwrap();
    let b = air.add_radio(AirRadioConfig::new(4, 4)).unwrap();
    mesh(&mut air, &[a, b]);
    send(&mut air, a, 0, 1);
    send(&mut air, a, 0, 2);
    // Accepted now, and dropped only when it would have started.
    let before_end = after(1).since_start() - Duration::from_millis(1);
    air.advance(SimInstant::from_start(before_end)).unwrap();
    assert_eq!(stats(&air, a).duty_cycle_refused, 0);
    assert_eq!(heard(&mut air, b, after(3)), vec![(a, 1, after(1))]);
    assert_eq!(stats(&air, a).duty_cycle_refused, 1);
    assert_eq!(stats(&air, a).transmitted, 1);
}

#[test]
fn the_same_seed_gives_the_same_schedule() {
    let run = |seed| {
        let access = Access::ListenFirst {
            slot: Duration::from_millis(5),
            max_backoff_slots: 16,
        };
        let mut air = air(access, seed);
        let ids = radios(&mut air, 6);
        for a in &ids {
            for b in &ids {
                if a != b {
                    air.set_range(*a, *b, Some(Ppm::new(100_000).unwrap()));
                }
            }
        }
        // Staggered, so listening and backoff decide who gets through.
        for (tag, id) in (0..).zip(&ids) {
            send(&mut air, *id, 7 * u64::from(tag), tag);
            send(&mut air, *id, 7 * u64::from(tag), tag + 10);
        }
        let all: Vec<_> = ids
            .iter()
            .map(|id| heard(&mut air, *id, after(100)))
            .collect();
        (
            all,
            ids.iter().map(|id| stats(&air, *id)).collect::<Vec<_>>(),
        )
    };
    let (heard, stats) = run(3);
    assert_eq!((heard.clone(), stats.clone()), run(3));
    // Not trivially equal: some frames got through and some didn't.
    assert!(heard.iter().any(|h| !h.is_empty()));
    assert!(stats.iter().any(|s| s.collided + s.lost + s.deferred > 0));
}

#[test]
fn bad_input_is_refused() {
    let mut air = air(Access::Aloha, 1);
    let ids = radios(&mut air, 2);
    let stranger = {
        let mut other = self::air(Access::Aloha, 2);
        radios(&mut other, 3)[2]
    };
    assert!(!air.set_range(ids[0], ids[0], Some(Ppm::ZERO)));
    assert!(!air.set_range(ids[0], stranger, Some(Ppm::ZERO)));
    assert!(air.stats(stranger).is_none());
    let long = air.send(ids[0], at_ms(0), vec![0; 256]);
    assert!(matches!(
        long,
        Err(AirError::Send(SendError::FrameTooLarge { .. }))
    ));
    assert_eq!(
        air.send(stranger, at_ms(0), vec![0]),
        Err(AirError::UnknownRadio)
    );
    assert_eq!(air.poll(stranger, at_ms(0)), Err(AirError::UnknownRadio));
    air.advance(at_ms(10)).unwrap();
    assert!(matches!(air.advance(at_ms(5)), Err(AirError::Clock(_))));
    assert!(matches!(
        air.poll(ids[1], at_ms(5)),
        Err(AirError::Clock(_))
    ));
    let zero = air.add_radio(AirRadioConfig::new(0, 1));
    assert!(matches!(zero, Err(AirError::Config(_))));
}

#[test]
fn a_channel_holds_at_most_max_radios() {
    let mut air = air(Access::Aloha, 1);
    radios(&mut air, MAX_RADIOS);
    let over = air.add_radio(AirRadioConfig::new(1, 1));
    assert_eq!(over, Err(AirError::TooManyRadios));
}
