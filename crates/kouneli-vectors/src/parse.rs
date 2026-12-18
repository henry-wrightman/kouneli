//! Reading the vectors' TOML, refusing anything their README doesn't
//! define, so a misspelt key can't make a case skip what it meant to test.

use std::time::Duration;

use kouneli_core::{Aspect, InboundConfig, Priority};
use toml::{Table, Value};

use crate::model::{Case, Len, Payload, Step};
use crate::{announces, groups};

/// Every case in one file's `text`.
pub(crate) fn file(text: &str) -> Result<Vec<Case>, String> {
    let table: Table = text.parse().map_err(|e| format!("not TOML: {e}"))?;
    let value = Value::Table(table);
    only(
        &value,
        &["format", "spec", "invariants", "description", "case"],
    )?;
    if get(&value, "format")?.as_integer() != Some(1) {
        return Err("vector format isn't 1".to_owned());
    }
    array(&value, "case")?.iter().map(case).collect()
}

fn case(value: &Value) -> Result<Case, String> {
    only(
        value,
        &["name", "description", "nodes", "inbound_capacity", "step"],
    )?;
    let name = field(value, "name")?;
    let nodes = array(value, "nodes")?
        .iter()
        .map(string)
        .collect::<Result<_, _>>()?;
    let inbound_capacity = value.get("inbound_capacity").map(whole).transpose()?;
    let steps = match value.get("step") {
        Some(steps) => steps
            .as_array()
            .ok_or("step isn't a list")?
            .iter()
            .map(step)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("{name}: {e}"))?,
        None => Vec::new(),
    };
    if steps.is_empty() {
        return Err(format!("{name} has no steps"));
    }
    if inbound_capacity.unwrap_or(0) > InboundConfig::default().default_capacity() {
        return Err(format!("{name} asks for more than a stream holds"));
    }
    Ok(Case {
        name,
        nodes,
        inbound_capacity,
        steps,
    })
}

fn step(value: &Value) -> Result<Step, String> {
    let op = field(value, "op")?;
    if let Some(other) = groups::parse(&op, value)?.or(announces::parse(&op, value)?) {
        return Ok(other);
    }
    only(value, keys(&op)?)?;
    let text = |key: &str| field(value, key);
    Ok(match op.as_str() {
        "subscribe" => Step::Subscribe {
            node: text("node")?,
            aspect: aspect(value)?,
        },
        "send" => Step::Send {
            from: text("from")?,
            to: text("to")?,
            aspect: aspect(value)?,
            class: class(&text("class")?)?,
            payload: payload(get(value, "payload")?)?,
            hold: Duration::from_millis(count(value, "hold_ms", 0)?),
            times: usize::try_from(count(value, "times", 1)?)
                .ok()
                .filter(|times| *times >= 1)
                .ok_or("times is at least 1")?,
            expect: expect(value)?,
        },
        "settle" => Step::Settle,
        "expect_inbound" => Step::ExpectInbound {
            node: text("node")?,
            aspect: aspect(value)?,
            payloads: array(value, "payloads")?
                .iter()
                .map(payload)
                .collect::<Result<_, _>>()?,
            dropped: count(value, "dropped", u64::MAX)?,
        },
        _ => Step::ExpectLinkQuality {
            node: text("node")?,
            peer: text("peer")?,
            present: get(value, "present")?
                .as_bool()
                .ok_or("present is true or false")?,
        },
    })
}

/// The keys each op other than the group and announce ops may have.
fn keys(op: &str) -> Result<&'static [&'static str], String> {
    Ok(match op {
        "subscribe" => &["op", "node", "aspect"],
        "send" => &[
            "op", "from", "to", "aspect", "class", "payload", "hold_ms", "times", "expect",
        ],
        "settle" => &["op"],
        "expect_inbound" => &["op", "node", "aspect", "payloads", "dropped"],
        "expect_link_quality" => &["op", "node", "peer", "present"],
        other => return Err(format!("unknown op {other}")),
    })
}

/// Refuses any key of `value` not in `allowed`.
pub(crate) fn only(value: &Value, allowed: &[&str]) -> Result<(), String> {
    let table = value.as_table().ok_or("expected a table")?;
    match table.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(format!("unknown key {key:?}")),
        None => Ok(()),
    }
}

pub(crate) fn get<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value.get(key).ok_or_else(|| format!("no {key}"))
}

pub(crate) fn string(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{value:?} isn't a string"))
}

pub(crate) fn field(value: &Value, key: &str) -> Result<String, String> {
    string(get(value, key)?)
}

pub(crate) fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    get(value, key)?
        .as_array()
        .ok_or_else(|| format!("{key} isn't a list"))
}

pub(crate) fn whole(value: &Value) -> Result<usize, String> {
    value
        .as_integer()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("{value:?} isn't a whole number"))
}

/// The count `key` holds, or `default` if it is absent; a `default` of
/// `u64::MAX` makes it required.
pub(crate) fn count(value: &Value, key: &str, default: u64) -> Result<u64, String> {
    match value.get(key) {
        None if default == u64::MAX => Err(format!("no {key}")),
        None => Ok(default),
        Some(n) => n
            .as_integer()
            .and_then(|n| u64::try_from(n).ok())
            .ok_or_else(|| format!("{key} isn't a whole number")),
    }
}

pub(crate) fn aspect(value: &Value) -> Result<Aspect, String> {
    let name = field(value, "aspect")?;
    Aspect::new(&name).map_err(|_| format!("bad aspect {name:?}"))
}

/// `"ok"`, or `{ error = "<kind>" }`.
pub(crate) fn expect(value: &Value) -> Result<Result<(), String>, String> {
    match get(value, "expect")? {
        Value::String(ok) if ok == "ok" => Ok(Ok(())),
        other => Ok(Err(field(other, "error")?)),
    }
}

pub(crate) fn payload(value: &Value) -> Result<Payload, String> {
    only(value, &["len", "byte"])?;
    let len = match get(value, "len")? {
        Value::Integer(n) => Len::Exact(usize::try_from(*n).map_err(|_| "bad len")?),
        Value::String(s) if s == "max" => Len::Max,
        Value::String(s) if s == "max+1" => Len::MaxPlusOne,
        other => return Err(format!("bad len {other:?}")),
    };
    let byte = get(value, "byte")?
        .as_integer()
        .and_then(|n| u8::try_from(n).ok())
        .ok_or("byte is 0 to 255")?;
    Ok(Payload { len, byte })
}

/// A class as spec §11 writes it.
pub(crate) fn class(name: &str) -> Result<Priority, String> {
    Priority::ALL
        .into_iter()
        .find(|class| class.name() == name)
        .ok_or_else(|| format!("unknown class {name}"))
}
