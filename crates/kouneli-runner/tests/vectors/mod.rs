//! The section 12 conformance vectors in `spec/vectors/api` (invariant
//! API-2): read from TOML, then run step by step against a [`Harness`].

pub mod announces;
pub mod groups;
pub mod nodes;
mod parse;
pub mod sim;

use std::collections::BTreeMap;
use std::time::Duration;

use kouneli_core::{
    AnnounceDataError, Aspect, Destination, GroupError, GroupId, HeardAnnounce, IdentityHash,
    Priority, SendError,
};

pub use parse::cases;
use parse::{class, only, payload, string};

/// A payload as a vector states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payload {
    len: Len,
    byte: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Len {
    Exact(usize),
    Max,
    MaxPlusOne,
}

impl Payload {
    /// The bytes an expectation names: an exact length, or the length the
    /// matching send worked out.
    fn expected(&self, to: &str, aspect: &Aspect, sent: &Sent, at: &str) -> Vec<u8> {
        let len = match self.len {
            Len::Exact(len) => len,
            Len::Max | Len::MaxPlusOne => {
                let key = (to.to_owned(), aspect.to_string(), self.byte);
                *sent
                    .get(&key)
                    .unwrap_or_else(|| panic!("{at}: expects a payload never sent"))
            }
        };
        vec![self.byte; len]
    }

    /// The bytes, given the sender's `max_payload` for the destination.
    pub fn bytes(&self, max: usize) -> Vec<u8> {
        let len = match self.len {
            Len::Exact(len) => len,
            Len::Max => max,
            Len::MaxPlusOne => max.checked_add(1).unwrap(),
        };
        vec![self.byte; len]
    }
}

/// One step of a case.
#[derive(Clone, Debug)]
pub enum Step {
    Subscribe {
        node: String,
        aspect: Aspect,
    },
    Send {
        from: String,
        to: String,
        aspect: Aspect,
        class: Priority,
        payload: Payload,
        hold: Duration,
        times: usize,
        expect: Result<(), String>,
    },
    Settle,
    ExpectInbound {
        node: String,
        aspect: Aspect,
        payloads: Vec<Payload>,
        dropped: u64,
    },
    ExpectLinkQuality {
        node: String,
        peer: String,
        present: bool,
    },
    DefineGroup {
        node: String,
        group: String,
        aspect: Aspect,
        members: Vec<String>,
        expect: Result<(), String>,
    },
    ForgetGroup {
        node: String,
        group: String,
    },
    SendGroup {
        from: String,
        group: String,
        class: Priority,
        payload: Payload,
        tried: Vec<String>,
        expect: Result<(), String>,
    },
    SetAnnounceData {
        node: String,
        aspect: Aspect,
        data: Vec<u8>,
        expect: Result<(), String>,
    },
    Announces {
        node: String,
        aspect: Aspect,
        expect: Result<(), String>,
    },
    ExpectAnnounces {
        node: String,
        aspect: Aspect,
        heard: Vec<(String, Vec<u8>)>,
        dropped: u64,
    },
}

/// One case: its nodes, their stream capacity, and its steps.
#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub nodes: Vec<String>,
    pub inbound_capacity: Option<usize>,
    pub steps: Vec<Step>,
}

/// What a backend offers the runner.
pub trait Harness {
    /// Subscribes `node` to `aspect`, keeping the stream for later steps.
    fn subscribe(&mut self, node: &str, aspect: &Aspect);
    /// `node`'s destination for `aspect`, registered and announced to every
    /// other node before this returns.
    fn destination(&mut self, node: &str, aspect: &Aspect) -> Destination;
    /// `from`'s `max_payload` for `to`.
    fn max_payload(&self, from: &str, to: &Destination) -> usize;
    /// Sends from `from`, held for `hold`: zero is a plain send.
    fn send(
        &mut self,
        from: &str,
        to: &Destination,
        class: Priority,
        payload: Vec<u8>,
        hold: Duration,
    ) -> Result<(), SendError>;
    /// Waits until every message sent has been delivered or dropped.
    fn settle(&mut self);
    /// Takes what `node`'s stream for `aspect` holds, and its drop count.
    fn drain(&mut self, node: &str, aspect: &Aspect) -> (Vec<Vec<u8>>, u64);
    /// Whether `node` reports link quality for `peer`.
    fn link_quality(&self, node: &str, peer: &str) -> bool;
    /// Defines a group on `node`.
    fn define_group(&mut self, node: &str, members: &[Destination]) -> Result<GroupId, GroupError>;
    /// Forgets a group on `node`.
    fn forget_group(&mut self, node: &str, group: &GroupId);
    /// Sends to a group from `from`: each member tried, and whether its
    /// send went out.
    fn send_group(
        &mut self,
        from: &str,
        group: &GroupId,
        class: Priority,
        payload: Vec<u8>,
    ) -> Result<Vec<(Destination, bool)>, SendError>;
    /// Sets `node`'s announce data for `aspect`.
    fn set_announce_data(
        &mut self,
        node: &str,
        aspect: &Aspect,
        data: Vec<u8>,
    ) -> Result<(), AnnounceDataError>;
    /// Opens `node`'s announce stream for `aspect`, kept for later steps.
    fn announces(&mut self, node: &str, aspect: &Aspect) -> Result<(), AnnounceDataError>;
    /// Takes what `node`'s announce stream for `aspect` holds, and its drop
    /// count.
    fn drain_announces(&mut self, node: &str, aspect: &Aspect) -> (Vec<HeardAnnounce>, u64);
    /// `node`'s identity.
    fn identity(&self, node: &str) -> IdentityHash;
}

/// Lengths each send used, by destination node, aspect and byte, so an
/// expectation of `max` means what the sender's `max_payload` gave.
type Sent = BTreeMap<(String, String, u8), usize>;

/// Runs `case` against `harness`, panicking with the case and step on the
/// first mismatch.
pub fn run(case: &Case, harness: &mut impl Harness) {
    let mut sent = Sent::new();
    let mut groups = groups::Groups::default();
    for (index, step) in case.steps.iter().enumerate() {
        let at = format!("{} step {index}", case.name);
        match step {
            Step::Subscribe { node, aspect } => harness.subscribe(node, aspect),
            Step::Send { .. } => send(step, harness, &mut sent, &at),
            Step::Settle => harness.settle(),
            Step::ExpectInbound {
                node,
                aspect,
                payloads,
                dropped,
            } => {
                let expected: Vec<Vec<u8>> = payloads
                    .iter()
                    .map(|p| p.expected(node, aspect, &sent, &at))
                    .collect();
                assert_eq!(harness.drain(node, aspect), (expected, *dropped), "{at}");
            }
            Step::ExpectLinkQuality {
                node,
                peer,
                present,
            } => {
                assert_eq!(harness.link_quality(node, peer), *present, "{at}");
            }
            Step::DefineGroup { .. } | Step::ForgetGroup { .. } | Step::SendGroup { .. } => {
                groups::run(step, harness, &mut groups, &mut sent, &at);
            }
            Step::SetAnnounceData { .. }
            | Step::Announces { .. }
            | Step::ExpectAnnounces { .. } => announces::run(step, harness, &at),
        }
    }
}

fn send(step: &Step, harness: &mut impl Harness, sent: &mut Sent, at: &str) {
    let Step::Send {
        from,
        to,
        aspect,
        class,
        payload,
        hold,
        times,
        expect,
    } = step
    else {
        return;
    };
    let destination = harness.destination(to, aspect);
    let bytes = payload.bytes(harness.max_payload(from, &destination));
    sent.insert((to.clone(), aspect.to_string(), payload.byte), bytes.len());
    for time in 0..*times {
        let result = harness
            .send(from, &destination, *class, bytes.clone(), *hold)
            .map_err(|error| kind(&error));
        assert_eq!(&result, expect, "{at}, send {time}");
    }
}

/// A send error in the vectors' snake case (`spec/vectors/README.md`).
fn kind(error: &SendError) -> String {
    match error {
        SendError::PayloadTooLarge { .. } => "payload_too_large",
        SendError::NoPath => "no_path",
        SendError::QueueFull { .. } => "queue_full",
        SendError::RateLimited => "rate_limited",
        SendError::NotPermitted => "not_permitted",
        SendError::Closed => "closed",
        SendError::UnknownGroup => "unknown_group",
        SendError::HoldFull => "hold_full",
        _ => "unsupported",
    }
    .to_owned()
}

/// The output of a future that is ready at once, as a node's sends are.
pub fn ready<F: std::future::Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(output) => output,
        std::task::Poll::Pending => panic!("a send should be ready at once"),
    }
}

/// Every payload `stream` holds, in the order it yields them, and its drop
/// count.
pub fn drain(stream: &kouneli_core::Inbound) -> (Vec<Vec<u8>>, u64) {
    let payloads = std::iter::from_fn(|| stream.try_recv())
        .map(|message| message.payload.to_vec())
        .collect();
    (payloads, stream.dropped())
}
