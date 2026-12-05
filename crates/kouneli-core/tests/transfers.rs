//! Chunked transfers through the section 12 API (spec §12, decision register
//! D137): the payload is checked against the transfer limit, not
//! `max_payload`, and a backend or `Network` that doesn't offer transfers
//! refuses them as unsupported.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::future::Future;
use std::sync::Mutex;

use bytes::Bytes;
use common::block_on;
use kouneli_core::{
    AnnounceDataError, Announces, Backend, GroupError, GroupId, GroupReceipt, Inbound,
    InboundConfig, Inboxes, Kouneli, Network, SendOptions,
};
use kouneli_types::limits::TRANSFER_PAYLOAD_MAX;
use kouneli_types::{
    Aspect, Destination, IdentityHash, LinkQuality, Priority, SendError, SendReceipt, Urgency,
};

/// A backend that records the transfers it is asked for, or, if `offers`
/// is false, leaves `send_transfer` to the trait.
struct Recorder {
    offers: bool,
    asked: Mutex<Vec<(Priority, usize, Urgency)>>,
}

impl Backend for Recorder {
    fn local_identity(&self) -> IdentityHash {
        IdentityHash::from_bytes([1; 16])
    }

    fn register(&self, _aspect: &Aspect) -> Destination {
        Destination::from_bytes([2; 16])
    }

    fn is_local(&self, _to: &Destination) -> bool {
        false
    }

    fn max_payload(&self, _to: &Destination) -> usize {
        100
    }

    fn send(&self, _: &Destination, _: Priority, _: Bytes) -> Result<SendReceipt, SendError> {
        Ok(SendReceipt::accepted())
    }

    fn send_transfer(
        &self,
        _to: &Destination,
        class: Priority,
        payload: Bytes,
        urgency: Urgency,
    ) -> Result<SendReceipt, SendError> {
        if !self.offers {
            return Err(SendError::Unsupported);
        }
        self.asked
            .lock()
            .unwrap()
            .push((class, payload.len(), urgency));
        Ok(SendReceipt::accepted())
    }

    fn link_quality(&self, _peer: &IdentityHash) -> Option<LinkQuality> {
        None
    }
}

/// A backend with only what the trait requires.
struct Plain;

impl Backend for Plain {
    fn local_identity(&self) -> IdentityHash {
        IdentityHash::from_bytes([1; 16])
    }

    fn register(&self, _aspect: &Aspect) -> Destination {
        Destination::from_bytes([2; 16])
    }

    fn is_local(&self, _to: &Destination) -> bool {
        false
    }

    fn max_payload(&self, _to: &Destination) -> usize {
        100
    }

    fn send(&self, _: &Destination, _: Priority, _: Bytes) -> Result<SendReceipt, SendError> {
        Ok(SendReceipt::accepted())
    }

    fn link_quality(&self, _peer: &IdentityHash) -> Option<LinkQuality> {
        None
    }
}

fn node() -> Kouneli<Recorder> {
    let backend = Recorder {
        offers: true,
        asked: Mutex::new(Vec::new()),
    };
    Kouneli::new(backend, Inboxes::new(InboundConfig::default()))
}

fn transfer<N: Network>(ami: &N, len: usize, urgency: Urgency) -> Result<SendReceipt, SendError> {
    let to = Destination::from_bytes([3; 16]);
    let payload = Bytes::from(vec![7; len]);
    block_on(ami.send_transfer(&to, Priority::Bulk, payload, urgency))
}

#[test]
fn a_transfer_may_be_larger_than_max_payload() {
    let ami = node();
    transfer(&ami, 101, Urgency::Normal).unwrap();
    transfer(&ami, TRANSFER_PAYLOAD_MAX, Urgency::Necessary).unwrap();
    assert_eq!(
        *ami.backend().asked.lock().unwrap(),
        [
            (Priority::Bulk, 101, Urgency::Normal),
            (Priority::Bulk, TRANSFER_PAYLOAD_MAX, Urgency::Necessary),
        ]
    );
}

#[test]
fn a_small_or_empty_transfer_is_still_a_transfer() {
    let ami = node();
    transfer(&ami, 0, Urgency::Normal).unwrap();
    transfer(&ami, 1, Urgency::Normal).unwrap();
    assert_eq!(ami.backend().asked.lock().unwrap().len(), 2);
}

#[test]
fn a_transfer_above_the_limit_never_reaches_the_backend() {
    let ami = node();
    assert_eq!(
        transfer(&ami, TRANSFER_PAYLOAD_MAX + 1, Urgency::Necessary).err(),
        Some(SendError::PayloadTooLarge {
            max: TRANSFER_PAYLOAD_MAX
        })
    );
    assert!(ami.backend().asked.lock().unwrap().is_empty());
}

#[test]
fn the_limit_leaves_room_for_the_class_byte() {
    assert_eq!(
        TRANSFER_PAYLOAD_MAX + 1,
        kouneli_types::limits::TRANSFER_BYTES_MAX
    );
}

#[test]
fn a_closed_node_refuses_transfers() {
    let ami = node();
    ami.close();
    assert_eq!(
        transfer(&ami, 10, Urgency::Normal).err(),
        Some(SendError::Closed)
    );
    assert!(ami.backend().asked.lock().unwrap().is_empty());
}

#[test]
fn a_backend_without_transfers_refuses_them_as_unsupported() {
    let ami = Kouneli::new(Plain, Inboxes::new(InboundConfig::default()));
    assert_eq!(
        transfer(&ami, 10, Urgency::Normal).err(),
        Some(SendError::Unsupported)
    );
}

#[test]
fn urgency_is_normal_unless_marked() {
    assert_eq!(Urgency::default(), Urgency::Normal);
}

/// A `Network` written before transfers existed, as an application's own
/// simulator or test fake is: it builds unchanged and refuses transfers.
struct Older;

impl Network for Older {
    fn local_identity(&self) -> IdentityHash {
        IdentityHash::from_bytes([1; 16])
    }

    fn max_payload(&self, _to: &Destination) -> usize {
        100
    }

    fn send(
        &self,
        _to: &Destination,
        _class: Priority,
        _payload: Bytes,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send {
        std::future::ready(Ok(SendReceipt::accepted()))
    }

    fn send_with(
        &self,
        _to: &Destination,
        _class: Priority,
        _payload: Bytes,
        _options: &SendOptions,
    ) -> impl Future<Output = Result<SendReceipt, SendError>> + Send {
        std::future::ready(Ok(SendReceipt::accepted()))
    }

    fn define_group(&self, _members: &[Destination]) -> Result<GroupId, GroupError> {
        Err(GroupError::Empty)
    }

    fn forget_group(&self, _group: &GroupId) {}

    fn send_group(
        &self,
        _group: &GroupId,
        _class: Priority,
        _payload: Bytes,
    ) -> impl Future<Output = Result<GroupReceipt, SendError>> + Send {
        std::future::ready(Err(SendError::UnknownGroup))
    }

    fn subscribe(&self, aspect: &Aspect) -> Inbound {
        let inboxes = Inboxes::new(InboundConfig::default());
        inboxes.stream(Destination::from_bytes([2; 16]), aspect)
    }

    fn link_quality(&self, _peer: &IdentityHash) -> Option<LinkQuality> {
        None
    }

    fn set_announce_data(&self, _aspect: &Aspect, _data: Bytes) -> Result<(), AnnounceDataError> {
        Err(AnnounceDataError::Unsupported)
    }

    fn announces(&self, _aspect: &Aspect) -> Result<Announces, AnnounceDataError> {
        Err(AnnounceDataError::Unsupported)
    }
}

#[test]
fn a_network_without_transfers_refuses_them_as_unsupported() {
    assert_eq!(
        transfer(&Older, 10, Urgency::Normal).err(),
        Some(SendError::Unsupported)
    );
}
