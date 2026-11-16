//! Path requests (spec §8, decision register D44, D45): a send that finds no
//! path asks every open interface for one. A request for one of the node's
//! own destinations is answered with its latest announce on the interface it
//! came in on, marked as a path response; a transport node answers for
//! others it has a path to with its relayed copy of their announce. Asking
//! is limited to once an interval per destination and answering to once a
//! longer interval per destination and interface, and requests take at most
//! a quarter of an interface's `control` queue, so they never crowd out
//! link handshakes.

use ami_crypto::fill_random;
use ami_route::Millis;
use ami_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use ami_types::{Destination, InterfaceId, Priority};
use ami_wire::{CONTEXT_PATH_RESPONSE, PATH_REQUEST_TAG_MAX, Packet, PathRequest};

use super::Engine;

/// Requests are small and unblock sends, so they queue with link handshakes.
const PATH_REQUEST_CLASS: Priority = Priority::Control;

/// A request is queued only while an interface's `control` queue holds
/// fewer frames than this, a quarter of it, so the rest stays for links
/// (D31).
const PATH_REQUEST_ROOM: usize = OUTBOUND_QUEUE_PER_CLASS / 4;

impl Engine {
    /// Asks every open interface with room for a path to `to`, unless it
    /// was asked for within the interval, too many requests are pending, or
    /// it is one of the node's own destinations. A transport node names
    /// itself in the request. With no interface to ask on, nothing is
    /// recorded, so the next send asks again.
    pub(super) fn request_path(&mut self, to: &Destination, now: Millis) {
        if self.destinations.contains_key(to) {
            return;
        }
        let ready: Vec<InterfaceId> = self
            .interfaces
            .iter()
            .copied()
            .filter(|interface| {
                self.outbound.queued(PATH_REQUEST_CLASS, *interface) < PATH_REQUEST_ROOM
            })
            .collect();
        if ready.is_empty() || !self.path_requests.ask(*to, now) {
            return;
        }
        let mut tag = [0; PATH_REQUEST_TAG_MAX];
        if fill_random(&mut tag).is_err() {
            return;
        }
        let bytes = PathRequest::new(*to, self.router.transport(), tag).encode();
        for interface in ready {
            let _ = self
                .outbound
                .push(PATH_REQUEST_CLASS, (interface, bytes.clone()));
        }
    }

    /// Answers a path request on the interface it arrived on: for one of
    /// the node's destinations with its latest announce there, or, on a
    /// transport node, for another destination it has a path to.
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
            self.answer_for_other(&wanted, interface, now);
            return;
        };
        if self.path_requests.answer(wanted, interface, now) {
            self.announce_latest(name, interface, CONTEXT_PATH_RESPONSE);
        }
    }

    /// Answers for another node's destination from the path table, at most
    /// once a minute on each interface (D45). Routing queues the answer
    /// within the interface's announce budget, and answers only on a
    /// transport node, with a live path that doesn't lead back out the
    /// interface the request came in on. An answer is recorded only once it
    /// is queued, so requests the node can't answer fill nothing.
    fn answer_for_other(&mut self, wanted: &Destination, interface: InterfaceId, now: Millis) {
        if self
            .path_requests
            .may_answer_for_other(*wanted, interface, now)
            && self.router.answer_path_request(wanted, interface, now)
        {
            self.path_requests
                .answered_for_other(*wanted, interface, now);
        }
    }
}
