//! Path requests (spec §8, decision register D44): a send that finds no path
//! asks every open interface for one, and a request for one of the node's
//! own destinations is answered with a fresh announce on the interface it
//! came in on, marked as a path response. Both are limited to once an
//! interval, so neither a busy sender nor a flood of requests costs more
//! than a request or a signature per destination and interface each
//! interval.

use ami_crypto::fill_random;
use ami_route::Millis;
use ami_types::{Destination, InterfaceId, Priority};
use ami_wire::{CONTEXT_PATH_RESPONSE, PATH_REQUEST_TAG_MAX, Packet, PathRequest};

use super::Engine;

/// Requests are small and unblock sends, so they queue with link handshakes.
const PATH_REQUEST_CLASS: Priority = Priority::Control;

impl Engine {
    /// Asks every open interface for a path to `to`, unless it was asked
    /// for within the interval or too many requests are pending. A transport
    /// node names itself in the request.
    pub(super) fn request_path(&mut self, to: &Destination, now: Millis) {
        if !self.path_requests.ask(*to, now) {
            return;
        }
        let mut tag = [0; PATH_REQUEST_TAG_MAX];
        if fill_random(&mut tag).is_err() {
            return;
        }
        let bytes = PathRequest::new(*to, self.router.transport(), tag).encode();
        let interfaces: Vec<InterfaceId> = self.interfaces.iter().copied().collect();
        for interface in interfaces {
            // An interface with no room misses this request; the next send
            // after the interval asks again.
            let _ = self
                .outbound
                .push(PATH_REQUEST_CLASS, (interface, bytes.clone()));
        }
    }

    /// Answers a path request for one of the node's destinations with a
    /// fresh announce on the interface it arrived on. Requests for anything
    /// else are ignored: only transport nodes answer for others.
    pub(super) fn take_path_request(
        &mut self,
        packet: &Packet<'_>,
        interface: InterfaceId,
        now: Millis,
    ) {
        let Ok(request) = PathRequest::parse(packet) else {
            return;
        };
        let wanted = request.destination();
        let Some(&name) = self.destinations.get(&wanted) else {
            return;
        };
        if self.path_requests.answer(wanted, interface, now) {
            self.announce_in(name, interface, CONTEXT_PATH_RESPONSE);
        }
    }
}
