//! Sends with options (spec §12, ADR 0012): without a hold, `send_with` is
//! `send`; with one, the payload is checked and the backend holds it, or a
//! backend that can't hold refuses it as unsupported. Closing the node ends
//! what the backend holds.

// Marks this file as test code, so Clippy lets it unwrap and index.
#![cfg(test)]

mod common;

use std::sync::Mutex;
use std::time::Duration;

use kouneli_core::{Kouneli, Backend, InboundConfig, Inboxes, Network};
use kouneli_types::{
    Aspect, Destination, IdentityHash, LinkQuality, Priority, SendError, SendOptions, SendReceipt,
};
use bytes::Bytes;
use common::block_on;

/// What the backend was asked to do: a plain send, or a hold of so long.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Send(usize),
    Hold(usize, Duration),
    Close,
}

/// A backend that records its sends and holds.
struct Recorder {
    asked: Mutex<Vec<Asked>>,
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

    fn send(&self, _: &Destination, _: Priority, payload: Bytes) -> Result<SendReceipt, SendError> {
        self.asked.lock().unwrap().push(Asked::Send(payload.len()));
        Ok(SendReceipt::accepted())
    }

    fn send_held(
        &self,
        to: &Destination,
        class: Priority,
        payload: Bytes,
        options: &SendOptions,
    ) -> Result<SendReceipt, SendError> {
        let _ = (to, class);
        self.asked
            .lock()
            .unwrap()
            .push(Asked::Hold(payload.len(), options.held_for()));
        Ok(SendReceipt::accepted())
    }

    fn close(&self) {
        self.asked.lock().unwrap().push(Asked::Close);
    }

    fn link_quality(&self, _peer: &IdentityHash) -> Option<LinkQuality> {
        None
    }
}

/// A backend that can't hold: it leaves `send_held` to the trait.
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
    let inboxes = Inboxes::new(InboundConfig::default());
    let backend = Recorder {
        asked: Mutex::new(Vec::new()),
    };
    Kouneli::new(backend, inboxes)
}

fn send_with(
    ami: &Kouneli<Recorder>,
    len: usize,
    options: &SendOptions,
) -> Result<SendReceipt, SendError> {
    let to = Destination::from_bytes([3; 16]);
    block_on(ami.send_with(&to, Priority::Payment, Bytes::from(vec![0; len]), options))
}

#[test]
fn without_a_hold_send_with_is_send() {
    let ami = node();
    send_with(&ami, 10, &SendOptions::new()).unwrap();
    let zero = SendOptions::new().hold(Duration::ZERO);
    send_with(&ami, 11, &zero).unwrap();
    assert_eq!(
        *ami.backend().asked.lock().unwrap(),
        [Asked::Send(10), Asked::Send(11)]
    );
}

#[test]
fn with_a_hold_the_backend_holds_it_for_that_long() {
    let ami = node();
    let hour = Duration::from_secs(3_600);
    send_with(&ami, 10, &SendOptions::new().hold(hour)).unwrap();
    assert_eq!(
        *ami.backend().asked.lock().unwrap(),
        [Asked::Hold(10, hour)]
    );
}

#[test]
fn a_held_payload_over_max_payload_never_reaches_the_backend() {
    let ami = node();
    let hold = SendOptions::new().hold(Duration::from_secs(60));
    send_with(&ami, 100, &hold).unwrap();
    ami.backend().asked.lock().unwrap().clear();
    assert_eq!(
        send_with(&ami, 101, &hold).err(),
        Some(SendError::PayloadTooLarge { max: 100 })
    );
    assert!(ami.backend().asked.lock().unwrap().is_empty());
}

#[test]
fn closing_ends_what_the_backend_holds_and_refuses_more() {
    let ami = node();
    ami.close();
    assert_eq!(*ami.backend().asked.lock().unwrap(), [Asked::Close]);
    let hold = SendOptions::new().hold(Duration::from_secs(60));
    assert_eq!(send_with(&ami, 1, &hold).err(), Some(SendError::Closed));
    assert_eq!(ami.backend().asked.lock().unwrap().len(), 1);
}

#[test]
fn a_backend_that_cant_hold_says_so() {
    let ami = Kouneli::new(Plain, Inboxes::new(InboundConfig::default()));
    let to = Destination::from_bytes([3; 16]);
    let hold = SendOptions::new().hold(Duration::from_secs(60));
    let held = block_on(ami.send_with(&to, Priority::Payment, Bytes::from_static(b"x"), &hold));
    assert_eq!(held.err(), Some(SendError::Unsupported));
}
