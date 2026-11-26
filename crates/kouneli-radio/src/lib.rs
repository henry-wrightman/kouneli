//! Radio rules (spec §7, invariants RADIO-1 and CRYPTO-1, decision
//! register D53): time on air for LoRa or a fixed bit rate, duty-cycle and
//! dwell limits, what each region allows on a channel, the transmit gate
//! that applies them to every frame (ADR 0015), and station identification
//! on an amateur channel (D106). No I/O, so every radio driver and
//! `kouneli-sim` share one implementation (spec §2).
//!
//! `kouneli-iface` re-exports this crate as `kouneli_iface::radio`, where it
//! began (D109).

mod bit_rate;
mod duty;
mod gate;
mod identify;
mod lora;
mod region;

pub use bit_rate::BitRateAirtime;

pub use duty::{AirtimeLimit, DutyCycleError, DutyCycleLimiter, LimitError, MAX_DUTY_HISTORY};
pub use gate::{
    AirtimeModel, HostLink, MAX_BACKLOG, PART_HEADER_ALLOWANCE, Refusal, Slot, TransmitGate,
    packet_airtime,
};
pub use identify::{
    CALLSIGN_FRAME_LEN, Callsign, IDENTIFICATION_INTERVAL, Identification, IdentificationError,
};
pub use lora::{
    Bandwidth, CodingRate, HeaderMode, LoraError, LoraParams, LowDataRateOptimize,
    MAX_LORA_PAYLOAD, SpreadingFactor,
};
pub use region::{Channel, ChannelSpan, RadioRules, Region, RegionError};
