//! The RNode's transmit gate (spec §7, invariants RADIO-1 and CRYPTO-1,
//! decision register D64): the radio-neutral [`TransmitGate`] with LoRa's
//! airtime and the RNode's serial link (ADR 0015 decision 2), built by
//! [`RnodeConfig::gate`].

use core::num::NonZeroU32;
use core::time::Duration;

use super::session::{ConfigError, RnodeConfig};
use crate::on_air::DRIVER_TURN;
use crate::radio::{AirtimeModel, HostLink, LoraParams, TransmitGate};

/// Preamble symbols allowed for each LoRa packet. The device's own is
/// *Hardware*, so this is a guess on the long side (*provisional*).
pub const PREAMBLE_ALLOWANCE: u16 = 20;

/// Time allowed for the device between taking a frame and starting to send
/// it, such as to check the channel is clear. *Hardware*, so *provisional*.
pub const DEVICE_DELAY_ALLOWANCE: Duration = Duration::from_millis(50);

/// The longest an RNode waits, listening first, once the channel clears
/// before it transmits: the access rule's backoff that a group packet's
/// deadline allows for (ADR 0016 decision 5, *provisional* until real
/// radios are measured, Phase 3 item 16).
pub const LISTEN_BACKOFF_MAX: Duration = Duration::from_millis(1_600);

/// An RNode's serial port speed (D57), in baud: bits a second, ten bits to
/// a byte. The port opens at it, and the gate charges each write at it.
pub(crate) const RNODE_BAUD: u32 = 115_200;

const SERIAL_BITS_PER_SECOND: NonZeroU32 = match NonZeroU32::new(RNODE_BAUD) {
    Some(rate) => rate,
    None => NonZeroU32::MIN,
};

/// The link from the host to an RNode: its serial port, and the device's
/// delay before it starts sending.
const RNODE_LINK: HostLink = HostLink {
    bits_per_second: SERIAL_BITS_PER_SECOND,
    device_delay: DEVICE_DELAY_ALLOWANCE,
};

impl RnodeConfig {
    /// The transmit gate for an RNode set up as this says, with no frames
    /// sent yet, identifying with its callsign if it has one.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] if the region refuses the channel, the transmit
    /// power or the callsign, its airtime limit can't be set up, or the
    /// identification interval is too short for its settings.
    pub fn gate(&self) -> Result<TransmitGate, ConfigError> {
        let config = self;
        let rules = config.rules()?;
        let lora = LoraParams::new(
            config.spreading_factor,
            config.channel.bandwidth,
            config.coding_rate,
        );
        let airtime = AirtimeModel::Lora(LoraParams {
            preamble_symbols: PREAMBLE_ALLOWANCE,
            ..lora
        });
        let gate = TransmitGate::with(rules, airtime, RNODE_LINK).map_err(ConfigError::Airtime)?;
        let gate = match config.identification {
            Some(identification) => gate.identifying(identification),
            None => gate,
        };
        if !gate.identification_fits(DRIVER_TURN) {
            return Err(ConfigError::IntervalTooShort);
        }
        Ok(gate)
    }
}

/// The longest an RNode takes to start transmitting a packet of `len` bytes
/// once it is handed over: the serial write and the device's delay. A
/// group packet's reply slot allows for it (D90).
#[must_use]
pub fn start_delay(len: usize) -> Duration {
    RNODE_LINK.start_delay(len)
}
