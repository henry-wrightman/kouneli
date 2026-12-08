//! The section 12 `Network` over a backend (decision register D29): sizes
//! checked before the backend sees a payload, streams per aspect, group sends
//! refused for a group not held, link quality passed through, and closing.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::sync::Mutex;

use bytes::Bytes;
use common::block_on;
use kouneli_core::{Backend, InboundConfig, Inboxes, Kouneli, Network};
use kouneli_types::{
    AnnounceDataError, Aspect, Delivery, Destination, GroupId, IdentityHash, LinkQuality, Priority,
    SendError, SendReceipt,
};

/// A backend that delivers every send back to its own node.
struct Loopback {
    inboxes: Inboxes,
    sent: Mutex<Vec<(Destination, Priority, usize)>>,
}

impl Backend for Loopback {
    fn local_identity(&self) -> IdentityHash {
        IdentityHash::from_bytes([1; 16])
    }

    fn register(&self, aspect: &Aspect) -> Destination {
        let first = aspect.as_str().bytes().next().unwrap_or(0);
        Destination::from_bytes([first; 16])
    }

    fn is_local(&self, _to: &Destination) -> bool {
        false
    }

    fn max_payload(&self, to: &Destination) -> usize {
        if to.as_bytes()[0] == 0xFF { 0 } else { 100 }
    }

    fn send(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
    ) -> Result<SendReceipt, SendError> {
        self.sent.lock().unwrap().push((*to, class, payload.len()));
        if self.inboxes.deliver(to, None, class, &payload) {
            Ok(SendReceipt::accepted())
        } else {
            Err(SendError::NoPath)
        }
    }

    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality> {
        (*peer == IdentityHash::from_bytes([2; 16])).then(|| LinkQuality::from_rtt(0, 5_000))
    }
}

fn node() -> Kouneli<Loopback> {
    let inboxes = Inboxes::new(InboundConfig::default());
    let backend = Loopback {
        inboxes: inboxes.clone(),
        sent: Mutex::new(Vec::new()),
    };
    Kouneli::new(backend, inboxes)
}

fn aspect(name: &str) -> Aspect {
    Aspect::new(name).unwrap()
}

#[test]
fn a_subscribed_aspect_receives_what_is_sent_to_it() {
    let ami = node();
    let inbound = ami.subscribe(&aspect("ithrane.zone"));
    let to = ami.backend().register(&aspect("ithrane.zone"));
    let receipt = block_on(ami.send(&to, Priority::Payment, Bytes::from_static(b"spend")));
    // The fake backend tracks nothing, so no answer is coming.
    assert_eq!(receipt.unwrap().delivery(), Delivery::Unconfirmed);
    let got = inbound.try_recv().unwrap();
    assert_eq!(got.class, Priority::Payment);
    assert_eq!(got.payload, Bytes::from_static(b"spend"));
    assert_eq!(ami.local_identity(), IdentityHash::from_bytes([1; 16]));
}

#[test]
fn api_1_a_payload_over_max_payload_never_reaches_the_backend() {
    let ami = node();
    let to = ami.backend().register(&aspect("ithrane.zone"));
    assert_eq!(ami.max_payload(&to), 100);
    let fits = block_on(ami.send(&to, Priority::Bulk, Bytes::from(vec![0; 100])));
    assert_eq!(fits.err(), Some(SendError::NoPath));
    let over = block_on(ami.send(&to, Priority::Bulk, Bytes::from(vec![0; 101])));
    assert_eq!(over.err(), Some(SendError::PayloadTooLarge { max: 100 }));
    let sent = ami.backend().sent.lock().unwrap().clone();
    assert_eq!(sent, [(to, Priority::Bulk, 100)]);
}

#[test]
fn a_destination_that_takes_nothing_refuses_even_an_empty_payload() {
    let ami = node();
    let nowhere = Destination::from_bytes([0xFF; 16]);
    assert_eq!(ami.max_payload(&nowhere), 0);
    let empty = block_on(ami.send(&nowhere, Priority::Bulk, Bytes::new()));
    assert_eq!(empty.err(), Some(SendError::NoPath));
    let one = block_on(ami.send(&nowhere, Priority::Bulk, Bytes::from_static(b"x")));
    assert_eq!(one.err(), Some(SendError::PayloadTooLarge { max: 0 }));
}

#[test]
fn a_group_send_to_a_group_not_held_is_refused() {
    let ami = node();
    let group = GroupId::from_bytes([3; 16]);
    let result = block_on(ami.send_group(&group, Priority::Consensus, Bytes::new()));
    assert_eq!(result.err(), Some(SendError::UnknownGroup));
    assert!(ami.backend().sent.lock().unwrap().is_empty());
}

#[test]
fn link_quality_comes_from_the_backend() {
    let ami = node();
    let peer = IdentityHash::from_bytes([2; 16]);
    assert_eq!(
        ami.link_quality(&peer),
        Some(LinkQuality::from_rtt(0, 5_000))
    );
    assert_eq!(ami.link_quality(&IdentityHash::from_bytes([4; 16])), None);
}

#[test]
fn after_close_sends_are_refused_and_streams_drain() {
    let ami = node();
    let inbound = ami.subscribe(&aspect("ithrane.zone"));
    let to = ami.backend().register(&aspect("ithrane.zone"));
    block_on(ami.send(&to, Priority::Bulk, Bytes::from_static(b"one"))).unwrap();
    ami.close();
    let after = block_on(ami.send(&to, Priority::Bulk, Bytes::from_static(b"two")));
    assert_eq!(after.err(), Some(SendError::Closed));
    assert!(block_on(inbound.recv()).is_some());
    assert!(block_on(inbound.recv()).is_none());
}

#[test]
fn a_send_does_nothing_until_awaited() {
    let ami = node();
    let to = ami.backend().register(&aspect("ithrane.zone"));
    let future = ami.send(&to, Priority::Bulk, Bytes::from_static(b"never"));
    drop(future);
    assert!(ami.backend().sent.lock().unwrap().is_empty());
    fn is_send<T: Send>(_: &T) {}
    let group = GroupId::from_bytes([3; 16]);
    is_send(&ami.send(&to, Priority::Bulk, Bytes::new()));
    is_send(&ami.send_group(&group, Priority::Bulk, Bytes::new()));
}

#[test]
fn after_close_nothing_is_registered_and_group_sends_are_closed_too() {
    let ami = node();
    ami.close();
    let inbound = ami.subscribe(&aspect("late.aspect"));
    assert!(block_on(inbound.recv()).is_none());
    let group = GroupId::from_bytes([3; 16]);
    let result = block_on(ami.send_group(&group, Priority::Bulk, Bytes::new()));
    assert_eq!(result.err(), Some(SendError::Closed));
}

#[test]
fn announce_data_goes_to_the_backend_until_the_node_closes() {
    let ami = node();
    let data = Bytes::from_static(b"binding");
    let set = ami.set_announce_data(&aspect("ithrane.zone"), data.clone());
    assert_eq!(set, Err(AnnounceDataError::Unsupported), "this backend's");
    ami.close();
    let set = ami.set_announce_data(&aspect("ithrane.zone"), data);
    assert_eq!(set, Err(AnnounceDataError::Closed));
}

#[test]
fn announces_need_the_backend_and_an_open_node() {
    let ami = node();
    let heard = ami.announces(&aspect("ithrane.zone"));
    assert_eq!(
        heard.err(),
        Some(AnnounceDataError::Unsupported),
        "this backend's"
    );
    ami.close();
    let heard = ami.announces(&aspect("ithrane.zone"));
    assert_eq!(heard.err(), Some(AnnounceDataError::Closed));
}

#[test]
fn dropping_the_node_ends_its_streams() {
    let ami = node();
    let inbound = ami.subscribe(&aspect("ithrane.zone"));
    drop(ami);
    assert!(block_on(inbound.recv()).is_none());
}
