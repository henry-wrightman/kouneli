//! Shared half-duplex radios (invariants RADIO-1 and RES-1): one transmitter
//! and one duty-cycle budget per interface, whatever channels it sends on.

// Marks the helpers below as test code, so Clippy lets them unwrap.
#![cfg(test)]

use kouneli_sim::{
    Bandwidth, Channel, ChannelConfig, CodingRate, DutyCycleError, DutyCycleLimit, LoraParams, Ppm,
    Radio, RadioConfig, SendError, SendOutcome, SimInstant, SimRng, SpreadingFactor,
};
use core::time::Duration;

type Interval = (SimInstant, SimInstant);

fn at_ms(ms: u64) -> SimInstant {
    SimInstant::from_start(Duration::from_millis(ms))
}

fn lora(sf: u8) -> LoraParams {
    LoraParams::new(
        SpreadingFactor::new(sf).unwrap(),
        Bandwidth::Khz125,
        CodingRate::Cr4_5,
    )
}

fn radio(tx_capacity: usize, duty: Option<(Duration, u32)>) -> Radio {
    let mut config = RadioConfig::new(tx_capacity);
    config.lora = Some(lora(7));
    config.duty_cycle = duty.map(|(window, ppm)| DutyCycleLimit {
        window,
        max_share: Ppm::new(ppm).unwrap(),
        history_capacity: 1_024,
    });
    Radio::new(config).unwrap()
}

fn channel(capacity: usize, loss: u32, seed: u64) -> Channel {
    let config = ChannelConfig {
        capacity,
        max_frame_bytes: 255,
        loss: Ppm::new(loss).unwrap(),
        base_delay: Duration::from_millis(2),
        jitter: Duration::from_millis(5),
    };
    Channel::new(config, SimRng::new(seed)).unwrap()
}

fn on_air(outcome: Result<SendOutcome, SendError>) -> Interval {
    match outcome.unwrap() {
        SendOutcome::Scheduled {
            tx_start, tx_end, ..
        }
        | SendOutcome::Lost { tx_start, tx_end } => (tx_start, tx_end),
    }
}

#[test]
fn one_duty_cycle_budget_covers_every_peer() {
    // The budget is 2.5 frames per window: two frames to two different peers
    // fit, and a third to either is refused, though each channel sent one.
    let airtime = lora(7).time_on_air(50).unwrap();
    let window = airtime.checked_mul(100).unwrap();
    let mut a = radio(8, Some((window, 25_000)));
    let (mut b, mut c) = (radio(8, None), radio(8, None));
    let (mut ab, mut ac) = (channel(8, 0, 1), channel(8, 0, 2));
    let first = on_air(ab.send(&mut a, &mut b, at_ms(0), vec![0; 50]));
    let second = on_air(ac.send(&mut a, &mut c, at_ms(0), vec![0; 50]));
    assert_eq!(
        second.0, first.1,
        "one transmitter sends one frame at a time"
    );
    let refused = Err(SendError::DutyCycle(DutyCycleError::Exceeded));
    assert_eq!(ab.send(&mut a, &mut b, at_ms(0), vec![0; 50]), refused);
    assert_eq!(ac.send(&mut a, &mut c, at_ms(0), vec![0; 50]), refused);
    assert_eq!(a.stats().transmitted, 2);
    assert_eq!(a.stats().duty_cycle_refused, 2);
    assert_eq!(ab.stats().duty_cycle_refused, 1);
}

#[test]
fn a_radio_waits_for_a_frame_it_hears_before_transmitting() {
    let (mut a, mut b) = (radio(8, None), radio(8, None));
    let (mut ab, mut ba) = (channel(8, 0, 1), channel(8, 0, 2));
    let (_, heard_until) = on_air(ab.send(&mut a, &mut b, at_ms(0), vec![0; 100]));
    assert_eq!(b.busy_until(), heard_until);
    let (start, _) = on_air(ba.send(&mut b, &mut a, at_ms(1), vec![0; 10]));
    assert_eq!(start, heard_until);
    assert_eq!(ab.stats().scheduled, 1);
    assert_eq!(ba.stats().scheduled, 1);
}

#[test]
fn a_frame_arriving_while_the_radio_transmits_is_missed() {
    let (mut a, mut b, mut c) = (radio(8, None), radio(8, None), radio(8, None));
    let (mut ac, mut ba) = (channel(8, 0, 1), channel(8, 0, 2));
    let (_, a_done) = on_air(ac.send(&mut a, &mut c, at_ms(0), vec![0; 100]));
    // B can't hear A's frame to C, so it transmits over it.
    let outcome = ba.send(&mut b, &mut a, at_ms(1), vec![0; 10]).unwrap();
    assert!(matches!(outcome, SendOutcome::Lost { tx_start, .. } if tx_start < a_done));
    assert_eq!(ba.stats().lost, 1);
    assert_eq!(ba.stats().missed_by_receiver, 1);
    assert_eq!(a.stats().missed_while_transmitting, 1);
    assert_eq!(
        ba.in_flight(),
        1,
        "a missed frame holds its slot while on the air"
    );
    assert_eq!(ba.poll(&mut a, a_done).unwrap(), None);
}

#[test]
fn a_radio_refuses_frames_beyond_its_transmit_queue() {
    let mut a = radio(2, None);
    let (mut b, mut c) = (radio(8, None), radio(8, None));
    let (mut ab, mut ac) = (channel(8, 0, 1), channel(8, 0, 2));
    assert!(ab.send(&mut a, &mut b, at_ms(0), vec![0; 50]).is_ok());
    assert!(ac.send(&mut a, &mut c, at_ms(0), vec![0; 50]).is_ok());
    let full = ab.send(&mut a, &mut b, at_ms(0), vec![0; 50]);
    assert_eq!(full, Err(SendError::TxQueueFull));
    assert_eq!((a.pending_tx(), ab.in_flight()), (2, 1));
    assert_eq!(ab.stats().tx_queue_full, 1);
    assert_eq!(a.stats().tx_queue_full, 1);
    // Both frames have left the air once the transmitter is free.
    let free = a.busy_until();
    assert!(ab.send(&mut a, &mut b, free, vec![0; 50]).is_ok());
    assert_eq!(a.pending_tx(), 1);
}

/// Three radios and a channel each way between every pair.
struct Mesh {
    radios: Vec<Radio>,
    /// (from, to, channel)
    channels: Vec<(usize, usize, Channel)>,
    /// Each radio's transmissions, and the frames it was sent and heard.
    sent: Vec<Vec<Interval>>,
    heard: Vec<Vec<Interval>>,
}

const RADIOS: usize = 3;
const TX_CAPACITY: usize = 3;
const CHANNEL_CAPACITY: usize = 2;
const WINDOW: Duration = Duration::from_secs(60);
/// 10% of [`WINDOW`].
const BUDGET: Duration = Duration::from_secs(6);

impl Mesh {
    fn new() -> Self {
        let radios = (0..RADIOS)
            .map(|_| radio(TX_CAPACITY, Some((WINDOW, 100_000))))
            .collect();
        let mut seeds = SimRng::new(40);
        let mut channels = Vec::new();
        for from in 0..RADIOS {
            for to in (0..RADIOS).filter(|to| *to != from) {
                channels.push((
                    from,
                    to,
                    channel(CHANNEL_CAPACITY, 100_000, seeds.next_u64()),
                ));
            }
        }
        let empty = vec![Vec::new(); RADIOS];
        let (sent, heard) = (empty.clone(), empty);
        Self {
            radios,
            channels,
            sent,
            heard,
        }
    }

    /// Sends a frame on channel `index` at `now`, checking RES-1 bounds.
    fn send(&mut self, index: usize, now: SimInstant, len: usize) -> Result<(), SendError> {
        let (from, to, ch) = &mut self.channels[index];
        let [tx, rx] = self.radios.get_disjoint_mut([*from, *to]).unwrap();
        let outcome = ch.send(tx, rx, now, vec![0; len]);
        assert!(tx.pending_tx() <= TX_CAPACITY && ch.in_flight() <= CHANNEL_CAPACITY);
        while ch.poll(rx, now).unwrap().is_some() {}
        match outcome? {
            SendOutcome::Scheduled {
                tx_start, tx_end, ..
            } => {
                self.sent[*from].push((tx_start, tx_end));
                self.heard[*to].push((tx_start, tx_end));
            }
            SendOutcome::Lost { tx_start, tx_end } => self.sent[*from].push((tx_start, tx_end)),
        }
        Ok(())
    }

    /// An hour of random traffic in every direction. Returns the refusals.
    fn run(&mut self, seed: u64) -> Vec<SendError> {
        let mut traffic = SimRng::new(seed);
        let mut refused = Vec::new();
        let mut now = SimInstant::ZERO;
        while now < at_ms(3_600_000) {
            now = now
                .checked_add(Duration::from_millis(traffic.at_most(400)))
                .unwrap();
            let index = usize::try_from(traffic.at_most(5)).unwrap();
            let len = usize::try_from(traffic.at_most(255)).unwrap();
            if let Err(e) = self.send(index, now, len) {
                refused.push(e);
            }
        }
        refused
    }
}

fn airtime_in(on_air: &[Interval], from: SimInstant, to: SimInstant) -> Duration {
    on_air
        .iter()
        .map(|(s, e)| (*s.max(&from), *e.min(&to)))
        .filter_map(|(s, e)| e.checked_duration_since(s))
        .sum()
}

#[test]
fn radio_1_a_shared_radio_stays_within_its_duty_cycle() {
    let mut mesh = Mesh::new();
    let refused = mesh.run(41);
    let duty = SendError::DutyCycle(DutyCycleError::Exceeded);
    assert!(refused.contains(&duty), "the traffic must hit the limit");
    for sent in &mesh.sent {
        assert!(sent.len() > 100);
        assert!(sent.windows(2).all(|w| w[0].1 <= w[1].0), "one transmitter");
        // The busiest window always ends where some transmission ends.
        for (_, end) in sent {
            let start = SimInstant::from_start(end.since_start().saturating_sub(WINDOW));
            assert!(
                airtime_in(sent, start, *end) <= BUDGET,
                "window ending {end:?}"
            );
        }
    }
}

#[test]
fn radio_1_a_half_duplex_radio_never_hears_while_transmitting() {
    let mut mesh = Mesh::new();
    mesh.run(42);
    let missed: u64 = mesh
        .radios
        .iter()
        .map(|r| r.stats().missed_while_transmitting)
        .sum();
    assert!(missed > 0, "the traffic must collide with transmissions");
    for (sent, heard) in mesh.sent.iter().zip(&mesh.heard) {
        assert!(heard.len() > 100);
        for (s, e) in heard {
            assert_eq!(
                airtime_in(sent, *s, *e),
                Duration::ZERO,
                "heard {s:?}..{e:?}"
            );
        }
    }
}

#[test]
fn res_1_shared_radio_and_channel_queues_stay_within_capacity() {
    let mut mesh = Mesh::new();
    // `Mesh::send` checks the bounds after every frame.
    let refused = mesh.run(43);
    assert!(refused.contains(&SendError::TxQueueFull));
    assert!(refused.contains(&SendError::QueueFull));
    for r in &mesh.radios {
        assert!(r.pending_tx() <= TX_CAPACITY);
    }
}
