//! LoRa radio limits (spec §7, invariants RADIO-1 and CRYPTO-1, decision
//! register D53): time on air, duty-cycle and dwell limits, and what each
//! region allows. No I/O, so the RNode driver and `ami-sim` share one
//! implementation (spec §2).

mod duty;
mod lora;
mod region;

pub use duty::{AirtimeLimit, DutyCycleError, DutyCycleLimiter, LimitError, MAX_DUTY_HISTORY};
pub use lora::{
    Bandwidth, CodingRate, HeaderMode, LoraError, LoraParams, LowDataRateOptimize,
    MAX_LORA_PAYLOAD, SpreadingFactor,
};
pub use region::{Channel, RadioRules, Region, RegionError};
