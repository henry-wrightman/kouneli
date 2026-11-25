//! Helpers for the shared-channel tests (D82): SF7 radios and 20-byte
//! frames.

use kouneli_sim::{
    Access, Air, AirConfig, AirRadioConfig, AirStats, Bandwidth, CodingRate, LoraParams, Ppm,
    RadioId, SimInstant, SimRng, SpreadingFactor,
};
use core::time::Duration;

pub const FRAME: usize = 20;

pub fn at_ms(ms: u64) -> SimInstant {
    SimInstant::from_start(Duration::from_millis(ms))
}

pub fn lora() -> LoraParams {
    let sf = SpreadingFactor::new(7).unwrap();
    LoraParams::new(sf, Bandwidth::Khz125, CodingRate::Cr4_5)
}

/// How long one test frame is on the air.
pub fn airtime() -> Duration {
    lora().time_on_air(FRAME).unwrap()
}

pub fn after(frames: u32) -> SimInstant {
    SimInstant::from_start(airtime().checked_mul(frames).unwrap())
}

pub const LISTEN: Access = Access::ListenFirst {
    slot: Duration::from_millis(20),
    max_backoff_slots: 0,
};

pub fn air(access: Access, seed: u64) -> Air {
    Air::new(
        AirConfig {
            lora: lora(),
            access,
        },
        SimRng::new(seed),
    )
}

pub fn radios(air: &mut Air, n: usize) -> Vec<RadioId> {
    let config = AirRadioConfig::new(8, 8);
    (0..n).map(|_| air.add_radio(config).unwrap()).collect()
}

/// Puts every pair of `ids` in range of each other, with no loss.
pub fn mesh(air: &mut Air, ids: &[RadioId]) {
    for a in ids {
        for b in ids {
            if a != b {
                assert!(air.set_range(*a, *b, Some(Ppm::ZERO)));
            }
        }
    }
}

pub fn send(air: &mut Air, from: RadioId, ms: u64, tag: u8) {
    air.send(from, at_ms(ms), vec![tag; FRAME]).unwrap();
}

/// Every frame `rx` has heard by `now`, as (sender, first byte, when).
pub fn heard(air: &mut Air, rx: RadioId, now: SimInstant) -> Vec<(RadioId, u8, SimInstant)> {
    air.advance(now).unwrap();
    let mut out = Vec::new();
    while let Some(h) = air.poll(rx, now).unwrap() {
        out.push((h.from, h.frame[0], h.at));
    }
    out
}

pub fn stats(air: &Air, id: RadioId) -> AirStats {
    air.stats(id).unwrap()
}
