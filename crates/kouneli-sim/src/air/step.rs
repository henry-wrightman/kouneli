//! Running an [`Air`]: frames end, then radios that are ready start, at each
//! event in time order.

use super::{Access, Air, AirError, Heard, RadioId};
use crate::clock::SimInstant;
use crate::rng::Ppm;
use core::time::Duration;

/// What becomes of a frame at one receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// Heard so far.
    Receiving,
    /// Overlapped by another frame at this receiver.
    Collided,
    /// The receiver was transmitting.
    Missed,
}

/// One receiver of a frame on the air.
#[derive(Debug)]
struct Reception {
    rx: RadioId,
    loss: Ppm,
    fate: Fate,
}

/// A frame on the air.
#[derive(Debug)]
pub(super) struct Airing {
    from: RadioId,
    start: SimInstant,
    end: SimInstant,
    frame: Vec<u8>,
    receptions: Vec<Reception>,
}

impl Air {
    /// The next frame `rx` heard by `now`, earliest first.
    ///
    /// # Errors
    ///
    /// [`AirError::UnknownRadio`], or a clock gone back.
    pub fn poll(&mut self, rx: RadioId, now: SimInstant) -> Result<Option<Heard>, AirError> {
        self.station(rx).ok_or(AirError::UnknownRadio)?;
        self.advance(now)?;
        let station = self.stations.get_mut(rx.0).ok_or(AirError::UnknownRadio)?;
        Ok(station.inbox.pop_front())
    }

    /// The next frame `from` put on the air that has ended by `now`, and
    /// when it ended, as a radio's driver reports it to its node (D93).
    ///
    /// # Errors
    ///
    /// As [`poll`](Self::poll).
    pub fn poll_sent(
        &mut self,
        from: RadioId,
        now: SimInstant,
    ) -> Result<Option<(Vec<u8>, SimInstant)>, AirError> {
        self.station(from).ok_or(AirError::UnknownRadio)?;
        self.advance(now)?;
        let station = self
            .stations
            .get_mut(from.0)
            .ok_or(AirError::UnknownRadio)?;
        Ok(station.sent.pop_front())
    }

    /// When something next happens: a frame ends, or a radio with a frame
    /// waiting may try to start.
    #[must_use]
    pub fn next_event(&self) -> Option<SimInstant> {
        let ends = self.on_air.iter().map(|a| a.end).min();
        let starts = self
            .stations
            .iter()
            .filter_map(super::Station::due)
            .map(|due| due.max(self.now))
            .min();
        match (ends, starts) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Handles every event up to `to`, then moves to `to`. Each pass ends a
    /// frame, starts one, drops one or moves a radio's next try later, so
    /// the loop ends.
    pub(super) fn run_until(&mut self, to: SimInstant) {
        while let Some(at) = self.next_event().filter(|at| *at <= to) {
            self.now = at;
            self.end_airings(at);
            self.start_ready(at);
        }
        self.now = to;
    }

    /// Ends every frame whose time on air is over by `at`, oldest first.
    fn end_airings(&mut self, at: SimInstant) {
        let mut done = Vec::new();
        let mut index = 0;
        while index < self.on_air.len() {
            if self.on_air.get(index).is_some_and(|a| a.end <= at) {
                done.push(self.on_air.remove(index));
            } else {
                index = index.saturating_add(1);
            }
        }
        for airing in done {
            if let Some(sender) = self.stations.get_mut(airing.from.0) {
                sender.transmitting = false;
                // As many as it may hold waiting: the oldest goes first.
                if sender.sent.len() >= sender.config.tx_capacity {
                    sender.sent.pop_front();
                }
                sender.sent.push_back((airing.frame.clone(), airing.end));
            }
            for reception in &airing.receptions {
                self.land(&airing, reception);
            }
        }
    }

    /// Counts or delivers one receiver's copy of a frame that has ended.
    fn land(&mut self, airing: &Airing, reception: &Reception) {
        let faded = reception.fate == Fate::Receiving && self.rng.chance(reception.loss);
        let Some(rx) = self.stations.get_mut(reception.rx.0) else {
            return;
        };
        let stats = &mut rx.stats;
        let counter = match reception.fate {
            Fate::Collided => &mut stats.collided,
            Fate::Missed => &mut stats.missed_while_transmitting,
            Fate::Receiving if faded => &mut stats.lost,
            Fate::Receiving if rx.inbox.len() >= rx.config.rx_capacity => &mut stats.inbox_full,
            Fate::Receiving => {
                rx.inbox.push_back(Heard {
                    at: airing.end,
                    from: airing.from,
                    frame: airing.frame.clone(),
                });
                &mut stats.heard
            }
        };
        *counter = counter.saturating_add(1);
    }

    /// Lets each radio whose next frame is due at `at` start it, wait, or
    /// drop it, in radio order.
    fn start_ready(&mut self, at: SimInstant) {
        for index in 0..self.stations.len() {
            let id = RadioId(index);
            let ready = self
                .stations
                .get(index)
                .is_some_and(|s| s.due().is_some_and(|due| due <= at));
            if !ready {
                continue;
            }
            // A wait that doesn't move the radio later would loop for ever.
            if let Some(clear_at) = self.wait_until(id, at).filter(|clear| *clear > at) {
                if let Some(station) = self.stations.get_mut(index) {
                    station.ready_at = clear_at;
                    station.stats.deferred = station.stats.deferred.saturating_add(1);
                }
                continue;
            }
            self.try_start(id, at);
        }
    }

    /// When a listening radio should try again, if it senses a frame that
    /// started before `at` and is still on the air.
    fn wait_until(&mut self, id: RadioId, at: SimInstant) -> Option<SimInstant> {
        let Access::ListenFirst {
            slot,
            max_backoff_slots,
        } = self.config.access
        else {
            return None;
        };
        let busy_until = self
            .on_air
            .iter()
            .filter(|a| a.start < at && a.receptions.iter().any(|r| r.rx == id))
            .map(|a| a.end)
            .max()?;
        let slots = self.rng.at_most(u64::from(max_backoff_slots));
        let slots = u32::try_from(slots).unwrap_or(max_backoff_slots);
        let backoff = slot.checked_mul(slots).unwrap_or(Duration::MAX);
        // A backoff past the end of simulated time waits for ever.
        let never = SimInstant::from_start(Duration::MAX);
        Some(busy_until.checked_add(backoff).unwrap_or(never))
    }

    /// Takes the radio's next frame and puts it on the air, unless its time
    /// overflows or the duty-cycle limit refuses it.
    fn try_start(&mut self, id: RadioId, at: SimInstant) {
        let Some(station) = self.stations.get_mut(id.0) else {
            return;
        };
        let Some(super::Waiting { frame, airtime, .. }) = station.queue.pop_front() else {
            return;
        };
        let Some(end) = at.checked_add(airtime) else {
            let overflow = &mut station.stats.time_overflow;
            *overflow = overflow.saturating_add(1);
            return;
        };
        if let Some(duty) = station.duty.as_mut()
            && duty.try_transmit(at, end).is_err()
        {
            let refused = &mut station.stats.duty_cycle_refused;
            *refused = refused.saturating_add(1);
            return;
        }
        station.transmitting = true;
        station.ready_at = end;
        station.stats.transmitted = station.stats.transmitted.saturating_add(1);
        station.stats.airtime = station.stats.airtime.saturating_add(airtime);
        self.begin(id, at, end, frame);
    }

    /// Puts a frame on the air: the sender stops hearing what it was
    /// receiving, and each radio in range either starts receiving it or, if
    /// it is transmitting or already hearing another frame, loses it, and
    /// that other frame with it.
    fn begin(&mut self, from: RadioId, start: SimInstant, end: SimInstant, frame: Vec<u8>) {
        for reception in self.receptions_at(from) {
            if reception.fate == Fate::Receiving {
                reception.fate = Fate::Missed;
            }
        }
        let in_range: Vec<_> = (0..)
            .zip(&self.stations)
            .filter_map(|(index, s)| Some((RadioId(index), *s.hears.get(&from)?, s.transmitting)))
            .collect();
        let mut receptions = Vec::with_capacity(in_range.len());
        for (rx, loss, transmitting) in in_range {
            let mut fate = if transmitting {
                Fate::Missed
            } else {
                Fate::Receiving
            };
            for other in self.receptions_at(rx) {
                fate = if transmitting {
                    Fate::Missed
                } else {
                    Fate::Collided
                };
                if other.fate == Fate::Receiving {
                    other.fate = Fate::Collided;
                }
            }
            receptions.push(Reception { rx, loss, fate });
        }
        self.on_air.push(Airing {
            from,
            start,
            end,
            frame,
            receptions,
        });
    }

    /// Every copy on the air that `rx` is receiving.
    fn receptions_at(&mut self, rx: RadioId) -> impl Iterator<Item = &mut Reception> {
        self.on_air
            .iter_mut()
            .flat_map(|a| &mut a.receptions)
            .filter(move |r| r.rx == rx)
    }
}
