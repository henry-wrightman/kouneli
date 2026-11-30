//! The vectors' announce steps (spec §12, ADR 0018): `set_announce_data`,
//! `announces` and `expect_announces`, as `spec/vectors/README.md` defines
//! them.

use kouneli_core::{AnnounceDataError, Announces, Aspect, HeardAnnounce};
use toml::Value;

use super::{Harness, Step, only, string};

/// The step for an announce op, or `None` for another op.
pub fn parse(op: &str, step: &Value) -> Option<Step> {
    let field = |name: &str| string(&step[name]);
    let aspect = || Aspect::new(&field("aspect")).unwrap();
    let expect = || match &step["expect"] {
        Value::String(ok) if ok == "ok" => Ok(()),
        other => Err(string(&other["error"])),
    };
    Some(match op {
        "set_announce_data" => {
            only(step, &["op", "node", "aspect", "data", "expect"]);
            Step::SetAnnounceData {
                node: field("node"),
                aspect: aspect(),
                data: data(&step["data"]),
                expect: expect(),
            }
        }
        "announces" => {
            only(step, &["op", "node", "aspect", "expect"]);
            Step::Announces {
                node: field("node"),
                aspect: aspect(),
                expect: expect(),
            }
        }
        "expect_announces" => {
            only(step, &["op", "node", "aspect", "heard", "dropped"]);
            let heard = step["heard"].as_array().unwrap().iter().map(|heard| {
                only(heard, &["from", "data"]);
                (string(&heard["from"]), data(&heard["data"]))
            });
            Step::ExpectAnnounces {
                node: field("node"),
                aspect: aspect(),
                heard: heard.collect(),
                dropped: u64::try_from(step["dropped"].as_integer().unwrap()).unwrap(),
            }
        }
        _ => return None,
    })
}

/// Announce data: `len` bytes of `byte`, or the bytes `hex` spells.
fn data(value: &Value) -> Vec<u8> {
    if let Some(hex) = value.get("hex") {
        only(value, &["hex"]);
        let hex = string(hex);
        assert!(hex.len().is_multiple_of(2), "odd hex {hex:?}");
        return hex
            .as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
    }
    only(value, &["len", "byte"]);
    let len = usize::try_from(value["len"].as_integer().unwrap()).unwrap();
    let byte = u8::try_from(value["byte"].as_integer().unwrap()).unwrap();
    vec![byte; len]
}

/// Runs one announce step.
pub fn run(step: &Step, harness: &mut impl Harness, at: &str) {
    match step {
        Step::SetAnnounceData {
            node,
            aspect,
            data,
            expect,
        } => {
            let set = harness.set_announce_data(node, aspect, data.clone());
            assert_eq!(&set.map_err(|e| kind(&e)), expect, "{at}");
        }
        Step::Announces {
            node,
            aspect,
            expect,
        } => {
            let opened = harness.announces(node, aspect);
            assert_eq!(&opened.map_err(|e| kind(&e)), expect, "{at}");
        }
        Step::ExpectAnnounces {
            node,
            aspect,
            heard,
            dropped,
        } => {
            // Naming a destination announces it to every node first.
            let expected: Vec<_> = heard
                .iter()
                .map(|(from, data)| {
                    let to = harness.destination(from, aspect);
                    (to, harness.identity(from), data.clone())
                })
                .collect();
            let (got, got_dropped) = harness.drain_announces(node, aspect);
            let got: Vec<_> = got
                .into_iter()
                .map(|h| (h.destination, h.identity, h.data.to_vec()))
                .collect();
            assert_eq!((got, got_dropped), (expected, *dropped), "{at}");
        }
        _ => {}
    }
}

/// Every announce `stream` holds, in the order it yields them, and its drop
/// count.
pub fn drain(stream: &Announces) -> (Vec<HeardAnnounce>, u64) {
    let heard = std::iter::from_fn(|| stream.try_recv()).collect();
    (heard, stream.dropped())
}

/// An announce data error in the vectors' snake case
/// (`spec/vectors/README.md`).
fn kind(error: &AnnounceDataError) -> String {
    match error {
        AnnounceDataError::TooLarge { .. } => "too_large",
        AnnounceDataError::Reserved => "reserved",
        AnnounceDataError::ReservedAspect => "reserved_aspect",
        AnnounceDataError::TooManyAspects => "too_many_aspects",
        AnnounceDataError::TooManyStreams => "too_many_streams",
        AnnounceDataError::Closed => "closed",
        _ => "unsupported",
    }
    .to_owned()
}
