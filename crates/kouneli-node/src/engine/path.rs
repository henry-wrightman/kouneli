//! Path requests (spec §8, decision register D44, D45, D46): a send that
//! finds no path asks every open interface for one. A request for one of the
//! node's own destinations is answered with its latest announce on the
//! interface it came in on, marked as a path response. A transport node
//! answers for others it has a path to with its relayed copy of their
//! announce, and passes on requests for those it has none to, answering the
//! interfaces that wait once a path comes. Asking is limited to once an
//! interval per destination and answering to once a longer interval per
//! destination and interface, and requests take at most a quarter of an
//! interface's `control` queue, so they never crowd out link handshakes.

use kouneli_crypto::fill_random;
use kouneli_route::Millis;
use kouneli_types::limits::OUTBOUND_QUEUE_PER_CLASS;
use kouneli_types::{Destination, InterfaceId, Priority};
use kouneli_wire::{CONTEXT_PATH_RESPONSE, PATH_REQUEST_TAG_MAX, Packet, PathRequest};

use super::Engine;

/// Requests are small and unblock sends, so they queue with link handshakes.
const PATH_REQUEST_CLASS: Priority = Priority::Control;

/// A request is queued only while an interface's `control` queue holds
/// fewer frames than this, a quarter of it, so the rest stays for links
/// (D31).
const PATH_REQUEST_ROOM: usize = OUTBOUND_QUEUE_PER_CLASS / 4;

/// Passed-on requests take at most half of that, so the node's own
/// requests keep room (D46).
const PASSED_ON_ROOM: usize = PATH_REQUEST_ROOM / 2;

impl Engine {
    /// Forgets what `interface` kept: the announces last sent there, the
    /// path requests waiting on it, its air timing and its air reports.
    pub(super) fn forget_announced_waits_and_air(&mut self, interface: InterfaceId) {
        self.announced.retain(|(_, on), _| *on != interface);
        self.path_waits.forget(interface);
        self.kouneli_mode.airs.remove(&interface);
        self.receipts.closed(interface);
        self.kouneli_mode.proof_budgets.remove(&interface);
        self.kouneli_mode
            .slot_proofs
            .retain(|proof| proof.interface != interface);
        // Its receipts go unconfirmed: the members were reached through it.
        self.kouneli_mode.group_waits.remove(&interface);
    }

    /// Asks every open interface with room for a path to `to`, unless it
    /// was asked for within the interval, too many requests are pending, or
    /// it is one of the node's own destinations. A transport node names
    /// itself in the request. With no interface to ask on, nothing is
    /// recorded, so the next send asks again.
    pub(super) fn request_path(&mut self, to: &Destination, now: Millis) {
        if self.destinations.contains_key(to) {
            return;
        }
        let ready = self.ready_for_requests(None, PATH_REQUEST_ROOM);
        if ready.is_empty() || !self.path_requests.ask(*to, now) {
            return;
        }
        let mut tag = [0; PATH_REQUEST_TAG_MAX];
        if fill_random(&mut tag).is_err() {
            return;
        }
        let request = PathRequest::new(*to, self.router.transport(), tag);
        self.push_request(&request, ready);
    }

    /// The open interfaces but `except` whose `control` queue holds fewer
    /// than `room` frames.
    fn ready_for_requests(&self, except: Option<InterfaceId>, room: usize) -> Vec<InterfaceId> {
        self.interfaces
            .iter()
            .copied()
            .filter(|interface| {
                Some(*interface) != except
                    && self.outbound.queued(PATH_REQUEST_CLASS, *interface) < room
            })
            .collect()
    }

    fn push_request(&mut self, request: &PathRequest, ready: Vec<InterfaceId>) {
        let bytes = request.encode();
        for interface in ready {
            let _ = self
                .outbound
                .push(PATH_REQUEST_CLASS, (interface, bytes.clone()));
        }
    }

    /// Takes a path request that arrived on `interface`: for one of the
    /// node's destinations, answers with its latest announce there. A
    /// transport node answers for another destination it has a path to on
    /// an open interface, and passes on the request when it has none.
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
        if let Some(&name) = self.destinations.get(&wanted) {
            if !self.path_requests.answer(wanted, interface, now) {
                return;
            }
            if self.is_kouneli_node(&wanted) {
                self.answer_kouneli_node(interface, now);
            } else {
                self.announce_latest(name, interface, CONTEXT_PATH_RESPONSE, now);
            }
            return;
        }
        if self.router.transport().is_none() {
            return;
        }
        if self.knows_path(&wanted, now) {
            self.answer_for_other(&wanted, interface, now);
        } else {
            self.pass_on(&request, interface, now);
        }
    }

    /// Passes on a request for a destination this transport node has no
    /// path to, one hop further, on every interface but the one it came in
    /// on, and records that interface as waiting for the answer (D46). A
    /// copy seen within the last minute came back round a loop and is
    /// dropped. Another request for a destination already waited on joins
    /// the wait and goes no further, and one the node asked for itself
    /// within the interval isn't passed on. A wait is started only for a
    /// request passed on within budget, so requests can't fill the table
    /// faster than the budget allows.
    fn pass_on(&mut self, request: &PathRequest, arrival: InterfaceId, now: Millis) {
        let wanted = request.destination();
        if self.path_waits.seen(wanted, request.tag(), now) {
            return;
        }
        if self.path_waits.join(wanted, arrival, now) {
            self.path_waits.remember(wanted, request.tag(), now);
            return;
        }
        let onward = self
            .router
            .transport()
            .and_then(|transport_id| request.relayed(transport_id));
        let ready = self.ready_for_requests(Some(arrival), PASSED_ON_ROOM);
        let Some(onward) = onward else {
            return;
        };
        if ready.is_empty()
            || !self.path_requests.may_ask(wanted, now)
            || !self.path_waits.spend(arrival, now)
        {
            return;
        }
        // `may_ask` just allowed it, so this records it.
        let _ = self.path_requests.ask(wanted, now);
        self.path_waits.start(wanted, arrival, now);
        self.path_waits.remember(wanted, request.tag(), now);
        self.push_request(&onward, ready);
    }

    /// Answers the interfaces waiting for a path to `destination`, now that
    /// an announce may have given this node one (D46).
    pub(super) fn answer_waiting(&mut self, destination: &Destination, now: Millis) {
        if !self.knows_path(destination, now) {
            return;
        }
        for interface in self.path_waits.take(destination, now) {
            self.answer_for_other(destination, interface, now);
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
