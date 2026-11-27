//! What the radio drivers share (D108, D110, D111): the next frame to hand
//! the device, chosen under one lock of the transmit gate, the station's
//! identification as a driver stops, when a written frame ends on air, and
//! how many drivers are still running.

use core::time::Duration;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use tokio::sync::mpsc::{self, error::TryRecvError};

use crate::radio::{CALLSIGN_FRAME_LEN, IDENTIFICATION_INTERVAL, MAX_BACKLOG, Slot, TransmitGate};

/// The longest a driver may take to come back to its queue: one timed
/// read.
pub(crate) const DRIVER_TURN: Duration = Duration::from_millis(100);

/// The longest the last frame can still be on air when a driver stops: the
/// gate books nothing to start more than the backlog ahead, and takes no
/// interval that can't hold the longest frame, up to the longest interval,
/// [`IDENTIFICATION_INTERVAL`].
const SIGN_OFF_WAIT_MAX: Duration = MAX_BACKLOG.saturating_add(IDENTIFICATION_INTERVAL);

/// What a driver hands the device next.
pub(crate) enum Next {
    /// Nothing yet.
    Wait,
    /// The interface is gone, or the gate poisoned: the driver stops.
    Stop,
    /// The station's identification, the callsign padded.
    Identify([u8; CALLSIGN_FRAME_LEN]),
    /// A packet the gate admitted: it, its frame and its slot.
    Packet(Vec<u8>, Vec<u8>, Slot),
    /// A packet refused, counted.
    Refused,
}

/// What goes next, decided under one lock of `gate` at one time: the
/// station's identification if the gate wants one, else the next packet in
/// `outgoing`, framed by `frame` and admitted, or refused. Nothing while the
/// radio is busy. Until `transmit`, nothing identifies and every packet is
/// refused before the gate charges anything (D104).
pub(crate) fn next(
    gate: &Mutex<TransmitGate>,
    epoch: Instant,
    outgoing: &mut mpsc::Receiver<Vec<u8>>,
    transmit: bool,
    frame: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Next {
    let Ok(mut gate) = gate.lock() else {
        return Next::Stop;
    };
    let now = epoch.elapsed();
    if now < gate.free_at() {
        return Next::Wait;
    }
    if transmit && gate.wants_identification(now, !outgoing.is_empty()) {
        return gate
            .identify(now)
            .map_or(Next::Wait, |(_, callsign)| Next::Identify(callsign));
    }
    let packet = match outgoing.try_recv() {
        Ok(packet) => packet,
        Err(TryRecvError::Empty) => return Next::Wait,
        Err(TryRecvError::Disconnected) => return Next::Stop,
    };
    let framed = frame(&packet).filter(|_| transmit);
    let slot = framed.as_ref().and_then(|_| gate.admit(&packet, now).ok());
    framed.zip(slot).map_or(Next::Refused, |(framed, slot)| {
        Next::Packet(packet, framed, slot)
    })
}

/// The identification a driver sends as it stops, if the station has sent
/// since it last identified (spec §7): admitted once the gate's last frame
/// is over.
pub(crate) fn sign_off(
    gate: &Mutex<TransmitGate>,
    epoch: Instant,
) -> Option<[u8; CALLSIGN_FRAME_LEN]> {
    let wait = sign_off_wait(&*gate.lock().ok()?, epoch.elapsed())?;
    thread::sleep(wait);
    let identified = gate.lock().ok()?.identify(epoch.elapsed());
    identified.ok().map(|(_, callsign)| callsign)
}

/// How long from `now` a driver stopping waits to identify, if it owes an
/// identification: until the gate's last frame is over, which may be past
/// the backlog, as the gate would refuse an identification booked to start
/// further ahead than that.
fn sign_off_wait(gate: &TransmitGate, now: Duration) -> Option<Duration> {
    let wait = gate.free_at().saturating_sub(now).min(SIGN_OFF_WAIT_MAX);
    gate.owes_identification().then_some(wait)
}

/// When a frame written just now in `slot` is over: the gate's end, or
/// later if the write took longer than it allowed, through the device's
/// `delay` and the airtime.
pub(crate) fn ended(epoch: Instant, slot: Slot, delay: Duration) -> Instant {
    let planned = epoch.checked_add(slot.end);
    let written = Instant::now()
        .checked_add(delay)
        .and_then(|at| at.checked_add(slot.airtime));
    planned.max(written).unwrap_or_else(Instant::now)
}

/// How many drivers started from one radio are still running, counting one
/// still identifying its station as it stops (spec §7, D111). Clones count
/// the same drivers.
#[derive(Clone, Debug, Default)]
pub struct Drivers(Arc<AtomicUsize>);

impl Drivers {
    /// The drivers still running.
    #[must_use]
    pub fn running(&self) -> usize {
        self.0.load(Ordering::Acquire)
    }

    /// Counts a driver as running until the guard is dropped, with the
    /// driver, as its thread ends.
    pub(crate) fn enter(&self) -> Running {
        self.0.fetch_add(1, Ordering::AcqRel);
        Running(Arc::clone(&self.0))
    }
}

/// One driver counted in [`Drivers`], until dropped.
#[derive(Debug)]
pub(crate) struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests;
