//! The RNode driver's identification as it stops, and the writing of each
//! identification the gate admits (spec §7, D106, D110).

use std::io::{self, ErrorKind, Read, Write};

use super::Driver;
use crate::on_air;
use crate::rnode::encode_packet;

impl<P: Read + Write> Driver<P> {
    /// Identifies once more as the driver stops, if the interface was
    /// dropped with the device set up, and the station has sent since it
    /// last identified (spec §7): once the last frame is over. After the
    /// session, the port failed or the port hung up, nothing more can be
    /// sent, so nothing is waited for.
    pub(super) fn sign_off(&mut self) {
        let set_up = self.session.is_configured() && !self.session.has_failed();
        if !set_up || !self.outgoing.is_closed() {
            return;
        }
        if let Some(frame) = on_air::sign_off(&self.gate, self.epoch) {
            let _ = self.identification(&frame);
        }
    }

    /// Writes the station's identification, admitted by the gate, as a
    /// packet the device sends. If the write fails, the gate takes the
    /// station as unidentified again.
    pub(super) fn identification(&mut self, callsign: &[u8]) -> io::Result<()> {
        let written = encode_packet(callsign)
            .map_err(|_| io::Error::from(ErrorKind::InvalidData))
            .and_then(|frame| self.write(&frame));
        if let Err(error) = written {
            if let Ok(mut gate) = self.gate.lock() {
                gate.identification_lost();
            }
            return Err(error);
        }
        Ok(())
    }
}
