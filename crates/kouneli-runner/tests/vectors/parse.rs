//! Reading the vectors' TOML, failing on anything their README doesn't
//! define.

use std::path::PathBuf;
use std::time::Duration;

use kouneli_core::{Aspect, Priority};
use toml::{Table, Value};

use super::{Case, Len, Payload, Step, announces, groups};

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
pub(super) fn only(value: &Value, allowed: &[&str]) {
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
        capacity <= kouneli_core::InboundConfig::default().default_capacity(),
        "{} asks for more than a stream holds",
        case.name
    );
    case
}

fn parse_step(step: &Value) -> Step {
    let op = string(&step["op"]);
    let other = groups::parse(&op, step).or_else(|| announces::parse(&op, step));
    if let Some(other_step) = other {
        return other_step;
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
            hold: Duration::from_millis(count(step, "hold_ms", 0)),
            times: usize::try_from(count(step, "times", 1))
                .ok()
                .filter(|times| *times >= 1)
                .expect("times is at least 1"),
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
        "send" => &[
            "op", "from", "to", "aspect", "class", "payload", "hold_ms", "times", "expect",
        ],
        "settle" => &["op"],
        "expect_inbound" => &["op", "node", "aspect", "payloads", "dropped"],
        _ => &["op", "node", "peer", "present"],
    }
}

pub(super) fn payload(value: &Value) -> Payload {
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

pub(super) fn class(name: &str) -> Priority {
    let names = ["control", "consensus", "payment", "sync", "bulk"];
    let rank = names.iter().position(|n| *n == name).unwrap();
    Priority::ALL[rank]
}

pub(super) fn string(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

/// An optional count in `step`, `default` if absent.
fn count(step: &Value, key: &str, default: u64) -> u64 {
    step.get(key).map_or(default, |value| {
        u64::try_from(value.as_integer().unwrap()).unwrap()
    })
}
