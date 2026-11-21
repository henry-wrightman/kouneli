//! The section 12 conformance vectors in `spec/vectors/api` (invariant
//! API-2): read from TOML, then run step by step against a [`Harness`].

pub mod groups;
pub mod nodes;
pub mod sim;

use std::collections::BTreeMap;
use std::path::PathBuf;

use ami_core::{Aspect, Destination, GroupError, GroupId, Priority, SendError};
use toml::{Table, Value};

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
    /// Sends from `from`.
    fn send(
        &mut self,
        from: &str,
        to: &Destination,
        class: Priority,
        payload: Vec<u8>,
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
        expect,
    } = step
    else {
        return;
    };
    let destination = harness.destination(to, aspect);
    let bytes = payload.bytes(harness.max_payload(from, &destination));
    sent.insert((to.clone(), aspect.to_string(), payload.byte), bytes.len());
    let result = harness
        .send(from, &destination, *class, bytes)
        .map_err(|error| kind(&error));
    assert_eq!(&result, expect, "{at}");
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

/// Every case in every vector file, files in name order.
pub fn cases() -> Vec<Case> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/vectors/api");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no vectors in {}", dir.display());
    files
        .iter()
        .flat_map(|file| parse_file(&std::fs::read_to_string(file).unwrap()))
        .collect()
}

/// Fails on any key the README doesn't define, so a misspelt one can't make
/// a case skip what it meant to test.
fn only(value: &Value, allowed: &[&str]) {
    for key in value.as_table().unwrap().keys() {
        assert!(allowed.contains(&key.as_str()), "unknown key {key:?}");
    }
}

fn parse_file(text: &str) -> Vec<Case> {
    let table: Table = text.parse().unwrap();
    only(
        &Value::Table(table.clone()),
        &["format", "spec", "invariants", "description", "case"],
    );
    assert_eq!(table["format"].as_integer(), Some(1), "vector format");
    table["case"]
        .as_array()
        .unwrap()
        .iter()
        .map(parse_case)
        .collect()
}

fn parse_case(value: &Value) -> Case {
    only(
        value,
        &["name", "description", "nodes", "inbound_capacity", "step"],
    );
    let case = Case {
        name: string(&value["name"]),
        nodes: value["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(string)
            .collect(),
        inbound_capacity: value
            .get("inbound_capacity")
            .map(|v| usize::try_from(v.as_integer().unwrap()).unwrap()),
        steps: value
            .get("step")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(parse_step)
            .collect(),
    };
    assert!(!case.steps.is_empty(), "{} has no steps", case.name);
    let capacity = case.inbound_capacity.unwrap_or(0);
    assert!(
        capacity <= ami_core::InboundConfig::default().default_capacity(),
        "{} asks for more than a stream holds",
        case.name
    );
    case
}

fn parse_step(step: &Value) -> Step {
    let op = string(&step["op"]);
    if let Some(group_step) = groups::parse(&op, step) {
        return group_step;
    }
    only(step, keys(&op));
    let field = |name: &str| string(&step[name]);
    let aspect = || Aspect::new(&field("aspect")).unwrap();
    match field("op").as_str() {
        "subscribe" => Step::Subscribe {
            node: field("node"),
            aspect: aspect(),
        },
        "send" => Step::Send {
            from: field("from"),
            to: field("to"),
            aspect: aspect(),
            class: class(&field("class")),
            payload: payload(&step["payload"]),
            expect: match &step["expect"] {
                Value::String(ok) if ok == "ok" => Ok(()),
                other => Err(string(&other["error"])),
            },
        },
        "settle" => Step::Settle,
        "expect_inbound" => Step::ExpectInbound {
            node: field("node"),
            aspect: aspect(),
            payloads: step["payloads"]
                .as_array()
                .unwrap()
                .iter()
                .map(payload)
                .collect(),
            dropped: u64::try_from(step["dropped"].as_integer().unwrap()).unwrap(),
        },
        "expect_link_quality" => Step::ExpectLinkQuality {
            node: field("node"),
            peer: field("peer"),
            present: step["present"].as_bool().unwrap(),
        },
        other => panic!("unknown op {other}"),
    }
}

/// The keys each op other than the group ops may have.
fn keys(op: &str) -> &'static [&'static str] {
    match op {
        "subscribe" => &["op", "node", "aspect"],
        "send" => &["op", "from", "to", "aspect", "class", "payload", "expect"],
        "settle" => &["op"],
        "expect_inbound" => &["op", "node", "aspect", "payloads", "dropped"],
        _ => &["op", "node", "peer", "present"],
    }
}

fn payload(value: &Value) -> Payload {
    only(value, &["len", "byte"]);
    let len = match &value["len"] {
        Value::Integer(n) => Len::Exact(usize::try_from(*n).unwrap()),
        Value::String(s) if s == "max" => Len::Max,
        Value::String(s) if s == "max+1" => Len::MaxPlusOne,
        other => panic!("bad len {other:?}"),
    };
    Payload {
        len,
        byte: u8::try_from(value["byte"].as_integer().unwrap()).unwrap(),
    }
}

fn class(name: &str) -> Priority {
    let names = ["control", "consensus", "payment", "sync", "bulk"];
    let rank = names.iter().position(|n| *n == name).unwrap();
    Priority::ALL[rank]
}

fn string(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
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
pub fn drain(stream: &ami_core::Inbound) -> (Vec<Vec<u8>>, u64) {
    let payloads = std::iter::from_fn(|| stream.try_recv())
        .map(|message| message.payload.to_vec())
        .collect();
    (payloads, stream.dropped())
}
