//! The vectors' announce steps (spec §12, ADR 0018): `set_announce_data`,
//! `announces` and `expect_announces`, as `spec/vectors/README.md` defines
//! them.

use kouneli_core::AnnounceDataError;
use toml::Value;

use crate::model::Step;
use crate::parse::{array, aspect, count, expect, field, get, only, string, whole};
use crate::run::{Harness, same};

/// The step for an announce op, or `None` for another op.
pub(crate) fn parse(op: &str, step: &Value) -> Result<Option<Step>, String> {
    Ok(Some(match op {
        "set_announce_data" => {
            only(step, &["op", "node", "aspect", "data", "expect"])?;
            Step::SetAnnounceData {
                node: field(step, "node")?,
                aspect: aspect(step)?,
                data: data(get(step, "data")?)?,
                expect: expect(step)?,
            }
        }
        "announces" => {
            only(step, &["op", "node", "aspect", "expect"])?;
            Step::Announces {
                node: field(step, "node")?,
                aspect: aspect(step)?,
                expect: expect(step)?,
            }
        }
        "expect_announces" => {
            only(step, &["op", "node", "aspect", "heard", "dropped"])?;
            let heard = array(step, "heard")?.iter().map(|heard| {
                only(heard, &["from", "data"])?;
                Ok((string(get(heard, "from")?)?, data(get(heard, "data")?)?))
            });
            Step::ExpectAnnounces {
                node: field(step, "node")?,
                aspect: aspect(step)?,
                heard: heard.collect::<Result<_, String>>()?,
                dropped: count(step, "dropped", u64::MAX)?,
            }
        }
        _ => return Ok(None),
    }))
}

/// Announce data: `len` bytes of `byte`, or the bytes `hex` spells.
fn data(value: &Value) -> Result<Vec<u8>, String> {
    if let Some(hex) = value.get("hex") {
        only(value, &["hex"])?;
        let hex = string(hex)?;
        if !hex.len().is_multiple_of(2) {
            return Err(format!("odd hex {hex:?}"));
        }
        return hex
            .as_bytes()
            .chunks(2)
            .map(|pair| {
                std::str::from_utf8(pair)
                    .ok()
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                    .ok_or_else(|| format!("bad hex {hex:?}"))
            })
            .collect();
    }
    only(value, &["len", "byte"])?;
    let len = whole(get(value, "len")?)?;
    let byte = get(value, "byte")?
        .as_integer()
        .and_then(|n| u8::try_from(n).ok())
        .ok_or("byte is 0 to 255")?;
    Ok(vec![byte; len])
}

/// Runs one announce step.
pub(crate) async fn run(step: &Step, harness: &mut impl Harness) -> Result<(), String> {
    match step {
        Step::SetAnnounceData {
            node,
            aspect,
            data,
            expect,
        } => {
            let set = harness.set_announce_data(node, aspect, data.clone());
            same(&set.map_err(|e| kind(&e)), expect)
        }
        Step::Announces {
            node,
            aspect,
            expect,
        } => {
            let opened = harness.announces(node, aspect);
            same(&opened.map_err(|e| kind(&e)), expect)
        }
        Step::ExpectAnnounces {
            node,
            aspect,
            heard,
            dropped,
        } => {
            // Naming a destination announces it to every node first.
            let mut expected = Vec::new();
            for (from, data) in heard {
                let to = harness.destination(from, aspect).await;
                expected.push((to, harness.identity(from), data.clone()));
            }
            let (got, got_dropped) = harness.drain_announces(node, aspect);
            let got: Vec<_> = got
                .into_iter()
                .map(|h| (h.destination, h.identity, h.data.to_vec()))
                .collect();
            same((got, got_dropped), (expected, *dropped))
        }
        _ => Ok(()),
    }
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
