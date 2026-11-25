//! Deterministic link simulator and simulator backend for tests. Dev-only
//! (spec §15, decision register D37).
//!
//! Nothing here reads the wall clock. Time is a [`SimClock`] that moves only
//! when the simulation advances it, and the simulation's randomness comes from
//! a [`SimRng`] seeded by the test, so the same seed and inputs give the same
//! schedule. The nodes a [`SimNet`] runs still draw their nonces from the
//! operating system through `kouneli-crypto` (D37).
//!
//! A [`Radio`] is one interface's half-duplex transceiver: LoRa time-on-air
//! ([`LoraParams`]), a bounded transmit queue and an optional duty-cycle limit
//! ([`DutyCycleLimiter`]) shared by every peer it talks to. A [`Channel`] is
//! one direction between two radios, with Bernoulli loss and a fixed delay
//! plus uniform jitter. A [`Link`] bundles a channel with a transmitter of its
//! own for simple point-to-point cases. An [`Air`] is a shared LoRa channel,
//! where one transmission reaches every radio in range and frames that
//! overlap at a receiver collide. Every queue has a stated capacity and
//! reports what it drops (spec §2), and simulated time never goes backwards.

mod air;
mod channel;
mod clock;
mod config;
mod duty;
mod link;
mod net;
mod radio;
mod rng;

pub use air::{
    Access, Air, AirConfig, AirError, AirRadioConfig, AirStats, Heard, MAX_RADIOS, RadioId,
};
pub use channel::{Channel, ChannelConfig};
pub use clock::{ClockError, SimClock, SimInstant};
pub use config::{ConfigError, MAX_DUTY_HISTORY, MAX_LINK_CAPACITY};
pub use duty::{DutyCycleError, DutyCycleLimit, DutyCycleLimiter};
pub use kouneli_iface::radio::{
    Bandwidth, CodingRate, HeaderMode, LoraError, LoraParams, LowDataRateOptimize,
    MAX_LORA_PAYLOAD, SpreadingFactor,
};
pub use link::{Delivery, Link, LinkConfig, LinkStats, SendError, SendOutcome};
pub use net::{AirId, ConnectError, MAX_AIRS, SimBackend, SimNet, SimNode};
pub use radio::{Radio, RadioConfig, RadioStats};
pub use rng::{Ppm, SimRng};
