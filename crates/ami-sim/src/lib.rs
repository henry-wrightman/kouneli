//! Deterministic link simulator for tests. Dev-only (spec §15).
//!
//! Nothing here reads the wall clock or the operating system's randomness.
//! Time is a [`SimClock`] that moves only when the simulation advances it, and
//! randomness comes from a [`SimRng`] seeded by the test, so the same seed and
//! inputs always give the same results.
//!
//! A [`Link`] is one direction of a point-to-point link. It models Bernoulli
//! loss, a fixed delay plus uniform jitter, LoRa time-on-air ([`LoraParams`])
//! and an optional duty-cycle limit ([`DutyCycleLimiter`]). Every queue has a
//! stated capacity and reports what it drops (spec §2).

mod clock;
mod config;
mod duty;
mod link;
mod lora;
mod rng;

pub use clock::{ClockError, SimClock, SimInstant};
pub use config::{ConfigError, MAX_DUTY_HISTORY, MAX_LINK_CAPACITY};
pub use duty::{DutyCycleError, DutyCycleLimit, DutyCycleLimiter};
pub use link::{Delivery, Link, LinkConfig, LinkStats, SendError, SendOutcome};
pub use lora::{
    Bandwidth, CodingRate, HeaderMode, LoraError, LoraParams, LowDataRateOptimize,
    MAX_LORA_PAYLOAD, SpreadingFactor,
};
pub use rng::{Ppm, SimRng};
