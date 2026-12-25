//! Sending chunked transfers (spec §12, §13, decision register D137): on
//! the link this node opens to the destination, one at a time per
//! destination, each frame in the transfer's class and only once its queue
//! has room.

use kouneli_link::{CHANNEL_WINDOW, LinkId};
use kouneli_route::Millis;
use kouneli_types::limits::{MTU, TRANSFER_PAYLOAD_MAX};
use kouneli_types::{Destination, InterfaceId, Priority, SendError, SendReceipt, Urgency};

use super::{Engine, micros};
use crate::links::{LinkSend, LinkState};

/// Interfaces slower than this, in bits a second, carry only transfers
/// marked necessary (spec §13).
pub const LOW_BANDWIDTH_BPS: u64 = 1_000_000;

/// Window places a transfer leaves for messages to the same destination,
/// so they go on the link, in their class, and are sent again if lost,
/// rather than as single packets (ADR 0020).
const MESSAGE_PLACES: usize = 2;

/// Messages a transfer may have awaiting acknowledgement on its link.
const TRANSFER_WINDOW: usize = CHANNEL_WINDOW - MESSAGE_PLACES;

/// What the transfer in progress to a destination does next.
enum Next {
    /// Waits for its link, for room, or for its answer.
    Wait,
    /// Ends, unconfirmed: its link is gone or can't be had.
    Drop,
    /// Binds to a link afresh, the last having run out of numbers.
    Again,
    /// Sends what it can on this open link.
    Send(LinkId),
}

impl Engine {
    /// Sends `payload` to `to` in `class` as a chunked transfer over the
    /// link this node opens to it, which the destination's stream receives
    /// whole (spec §12, D137). The receipt settles on the destination's
    /// answer. A send refused for want of a path asks for one.
    ///
    /// # Errors
    ///
    /// [`SendError::PayloadTooLarge`] above
    /// [`TRANSFER_PAYLOAD_MAX`], [`SendError::NoPath`] without a path and
    /// keys for `to`, [`SendError::NotPermitted`] if links are off or the
    /// path's interface may not carry it (§7, §13), or
    /// [`SendError::QueueFull`] past the transfers this node holds.
    pub fn send_transfer(
        &mut self,
        to: &Destination,
        class: Priority,
        payload: &[u8],
        urgency: Urgency,
        now: Millis,
    ) -> Result<SendReceipt, SendError> {
        if payload.len() > TRANSFER_PAYLOAD_MAX {
            return Err(SendError::PayloadTooLarge {
                max: TRANSFER_PAYLOAD_MAX,
            });
        }
        let checked = self.transfer_allowed(to, urgency, now);
        if matches!(checked, Err(SendError::NoPath)) {
            self.request_path(to, now);
        }
        checked?;
        let mut body = Vec::new();
        body.try_reserve_exact(payload.len().saturating_add(1))
            .map_err(|_| SendError::QueueFull { class })?;
        body.push(class.rank());
        body.extend_from_slice(payload);
        let receipt = self.transfers.admit(*to, class, urgency, body)?;
        self.pump_transfer(to, now);
        Ok(receipt)
    }

    /// Whether a transfer to `to` may be sent now: links on, and a path to
    /// it on an open interface that may carry it (§7, §13). A link already
    /// open to `to` must be able to carry it too, since the transfer goes
    /// on it wherever the path has moved (D86).
    fn transfer_allowed(
        &self,
        to: &Destination,
        urgency: Urgency,
        now: Millis,
    ) -> Result<(), SendError> {
        if !self.open_links {
            return Err(SendError::NotPermitted);
        }
        let path = self.router.path(to, now).ok_or(SendError::NoPath)?;
        let interface = path.interface();
        if !self.interfaces.contains(&interface) || self.router.identity(to).is_none() {
            return Err(SendError::NoPath);
        }
        let linked = self
            .links
            .opened_to(to)
            .and_then(|id| self.links.interface_of(id));
        let carried = linked.is_none_or(|on| self.carries(on, urgency));
        if !carried
            || !self.carries(interface, urgency)
            || !self.outbound.encryption_allowed(interface)
        {
            return Err(SendError::NotPermitted);
        }
        Ok(())
    }

    /// Whether `interface` may carry a transfer of `urgency`: only
    /// necessary ones on a low-bandwidth interface (spec §13).
    fn carries(&self, interface: InterfaceId, urgency: Urgency) -> bool {
        urgency == Urgency::Necessary || !self.low_bandwidth.contains(&interface)
    }

    /// Moves every transfer on as far as its link and queues allow.
    pub(super) fn pump_transfers(&mut self, now: Millis) {
        if self.transfers.len() == 0 {
            return;
        }
        for to in self.transfers.destinations() {
            self.pump_transfer(&to, now);
        }
    }

    /// Moves the transfers to `to` on. Each pass waits, sends, or ends a
    /// transfer, of which a destination has at most four, so it ends.
    fn pump_transfer(&mut self, to: &Destination, now: Millis) {
        loop {
            match self.next_step(to, now) {
                Next::Wait => return,
                Next::Drop => self.transfers.finish(to, false),
                Next::Again => {}
                Next::Send(id) => {
                    self.send_frames(to, id, now);
                    return;
                }
            }
        }
    }

    fn next_step(&mut self, to: &Destination, now: Millis) -> Next {
        let Some(sending) = self.transfers.front(to) else {
            return Next::Wait;
        };
        let (bound, started, frames) = (sending.link, sending.started, sending.frames);
        let urgency = sending.urgency;
        let Some(id) = bound.or_else(|| self.bind_link(to, urgency, now)) else {
            // Ends this one only: a moment's full queue shouldn't end the
            // rest (D137). The next pass tries the next.
            self.transfers.finish(to, false);
            return Next::Wait;
        };
        // A link left on a slow interface by a path that moved (D86).
        let carried = self
            .links
            .interface_of(id)
            .is_some_and(|on| self.carries(on, urgency));
        if !started && !carried {
            return Next::Drop;
        }
        match self.links.state(id) {
            LinkState::Gone => Next::Drop,
            LinkState::Opening => Next::Wait,
            LinkState::Open { left, outstanding } => {
                match on_open(started, left, frames, outstanding) {
                    OnOpen::Send => Next::Send(id),
                    OnOpen::Wait => Next::Wait,
                    OnOpen::Renew => {
                        let close = self.links.close(id);
                        self.queue_control(close);
                        if let Some(sending) = self.transfers.front(to) {
                            sending.link = None;
                        }
                        Next::Again
                    }
                }
            }
        }
    }

    /// Binds the transfer in progress to `to` to the link this node opened
    /// to it, starting one if there is none.
    fn bind_link(&mut self, to: &Destination, urgency: Urgency, now: Millis) -> Option<LinkId> {
        if self.links.opened_to(to).is_none() && self.open_links {
            let path = self.router.path(to, now)?;
            let route = (path.interface(), path.next_hop());
            let identity = self.router.identity(to)?;
            if self.interfaces.contains(&route.0) && self.carries(route.0, urgency) {
                self.start_link(to, &identity, route, now);
            }
        }
        let id = self.links.opened_to(to)?;
        self.transfers.front(to)?.link = Some(id);
        Some(id)
    }

    /// Sends the transfer's frames on link `id` while its class queue has
    /// room and the link's window takes them. A frame the window refuses
    /// is held and sent first next time.
    fn send_frames(&mut self, to: &Destination, id: LinkId, now: Millis) {
        let Some(on) = self.links.interface_of(id) else {
            return;
        };
        loop {
            let Some(sending) = self.transfers.front(to) else {
                return;
            };
            let class = sending.class;
            if sending.is_sent() {
                sending.finished_us.get_or_insert(micros(now));
                return;
            }
            if !self.outbound.has_room(class, on) {
                return;
            }
            if matches!(
                self.links.state(id),
                LinkState::Open { outstanding, .. } if outstanding >= TRANSFER_WINDOW
            ) {
                return;
            }
            let Some(frame) = sending.next_frame(micros(now)) else {
                return;
            };
            match self.links.send_frame(id, &frame, class.rank(), micros(now)) {
                LinkSend::Sent(on, packet, _) => {
                    // Checked for room first; if it is dropped, the link
                    // sends it again.
                    let _ = packet
                        .packet()
                        .encode(MTU)
                        .is_ok_and(|bytes| self.outbound.push(class, (on, bytes)));
                }
                LinkSend::Busy => {
                    sending.hold(frame);
                    return;
                }
                LinkSend::Closed(close) => {
                    self.queue_control(close);
                    self.transfers.finish(to, false);
                    return;
                }
            }
        }
    }
}

/// What a transfer does with an open link.
#[derive(Debug, PartialEq, Eq)]
enum OnOpen {
    /// Sends on it, or, all sent, waits there for its answer.
    Send,
    /// Waits until nothing on it awaits acknowledgement.
    Wait,
    /// Has it closed so a new link starts (D24).
    Renew,
}

/// What a transfer of `frames` link messages, `started` or not, does with
/// an open link that has `left` sequence numbers and `outstanding` messages
/// awaiting acknowledgement. One not yet started needs a number for every
/// frame; a spent link closes once nothing awaits acknowledgement.
const fn on_open(started: bool, left: u32, frames: u32, outstanding: usize) -> OnOpen {
    if started || left >= frames {
        OnOpen::Send
    } else if outstanding > 0 {
        OnOpen::Wait
    } else {
        OnOpen::Renew
    }
}

#[cfg(test)]
mod tests {
    use super::{OnOpen, on_open};

    #[test]
    fn a_transfer_starts_only_on_a_link_with_a_number_for_every_frame() {
        assert_eq!(on_open(false, 11, 11, 3), OnOpen::Send);
        assert_eq!(on_open(false, 10, 11, 0), OnOpen::Renew);
        assert_eq!(on_open(false, 10, 11, 1), OnOpen::Wait);
        // Once started it stays on its link, which closes if it runs out.
        assert_eq!(on_open(true, 0, 11, 0), OnOpen::Send);
    }
}
