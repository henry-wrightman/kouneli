//! The vectors' group steps (spec §12, ADR 0011): `define_group`,
//! `forget_group` and `send_group`, as `spec/vectors/README.md` defines them.

use std::collections::BTreeMap;

use kouneli_core::{Aspect, Destination, GroupError, GroupId};
use toml::Value;

use crate::model::{Sent, Step};
use crate::parse::{array, aspect, class, expect, field, get, only, payload, string};
use crate::run::{Harness, kind, same};

/// Groups by the names a case gives them: their ids, and the aspect and
/// member nodes they were defined with.
#[derive(Default)]
pub(crate) struct Groups {
    ids: BTreeMap<String, GroupId>,
    lists: BTreeMap<String, (Aspect, Vec<String>)>,
}

impl Groups {
    /// The id `group` was first defined with.
    fn id(&self, group: &str) -> Result<GroupId, String> {
        self.ids
            .get(group)
            .copied()
            .ok_or_else(|| format!("group {group:?} was never defined"))
    }
}

/// The step for a group op, or `None` for another op.
pub(crate) fn parse(op: &str, step: &Value) -> Result<Option<Step>, String> {
    let names = |key: &str| -> Result<Vec<String>, String> {
        array(step, key)?.iter().map(string).collect()
    };
    Ok(Some(match op {
        "define_group" => {
            only(
                step,
                &["op", "node", "group", "aspect", "members", "expect"],
            )?;
            Step::DefineGroup {
                node: field(step, "node")?,
                group: field(step, "group")?,
                aspect: aspect(step)?,
                members: names("members")?,
                expect: expect(step)?,
            }
        }
        "forget_group" => {
            only(step, &["op", "node", "group"])?;
            Step::ForgetGroup {
                node: field(step, "node")?,
                group: field(step, "group")?,
            }
        }
        "send_group" => {
            let fields = ["op", "from", "group", "class", "payload", "tried", "expect"];
            only(step, &fields)?;
            Step::SendGroup {
                from: field(step, "from")?,
                group: field(step, "group")?,
                class: class(&field(step, "class")?)?,
                payload: payload(get(step, "payload")?)?,
                tried: names("tried")?,
                expect: expect(step)?,
            }
        }
        _ => return Ok(None),
    }))
}

/// Runs one group step.
pub(crate) async fn run(
    step: &Step,
    harness: &mut impl Harness,
    groups: &mut Groups,
    sent: &mut Sent,
) -> Result<(), String> {
    match step {
        Step::DefineGroup {
            node,
            group,
            aspect,
            members,
            expect,
        } => {
            let mut destinations = Vec::new();
            for member in members {
                destinations.push(harness.destination(member, aspect).await);
            }
            let defined = harness.define_group(node, &destinations);
            let result = defined.as_ref().map(|_| ()).map_err(group_kind);
            same(&result, expect)?;
            if let Ok(id) = defined {
                let first = *groups.ids.entry(group.clone()).or_insert(id);
                same(id, first).map_err(|e| format!("every node derives one group: {e}"))?;
                groups
                    .lists
                    .insert(group.clone(), (aspect.clone(), members.clone()));
            }
            Ok(())
        }
        Step::ForgetGroup { node, group } => {
            harness.forget_group(node, &groups.id(group)?);
            Ok(())
        }
        Step::SendGroup { .. } => send(step, harness, groups, sent).await,
        _ => Ok(()),
    }
}

async fn send(
    step: &Step,
    harness: &mut impl Harness,
    groups: &Groups,
    sent: &mut Sent,
) -> Result<(), String> {
    let Step::SendGroup {
        from,
        group,
        class,
        payload,
        tried,
        expect,
    } = step
    else {
        return Ok(());
    };
    let (aspect, members) = groups
        .lists
        .get(group)
        .ok_or_else(|| format!("group {group:?} was never defined"))?;
    let mut by_destination = BTreeMap::new();
    let mut smallest: Option<usize> = None;
    for member in members {
        let to = harness.destination(member, aspect).await;
        by_destination.insert(to, member.clone());
        if member != from {
            let max = harness.max_payload(from, &to);
            smallest = Some(smallest.map_or(max, |least| least.min(max)));
        }
    }
    let bytes = payload.bytes(smallest.unwrap_or(0))?;
    let result = harness.send_group(from, &groups.id(group)?, *class, bytes.clone());
    let mut got = Vec::new();
    if let Ok(results) = &result {
        got = members_sent(results, &by_destination)?;
        for member in &got {
            let key = (member.clone(), aspect.to_string(), payload.byte);
            sent.insert(key, bytes.len());
        }
    }
    got.sort();
    let mut expected = tried.clone();
    expected.sort();
    same(got, expected).map_err(|e| format!("the members tried: {e}"))?;
    same(&result.map(|_| ()).map_err(|e| kind(&e)), expect)
}

/// The members a group send's receipt names, each of whose sends must have
/// gone out.
fn members_sent(
    results: &[(Destination, bool)],
    by_destination: &BTreeMap<Destination, String>,
) -> Result<Vec<String>, String> {
    results
        .iter()
        .map(|(to, ok)| {
            let member = by_destination
                .get(to)
                .ok_or_else(|| format!("the receipt names a non-member {to}"))?;
            if *ok {
                Ok(member.clone())
            } else {
                Err(format!("the send to member {member} failed"))
            }
        })
        .collect()
}

/// A group error in the vectors' snake case (`spec/vectors/README.md`).
fn group_kind(error: &GroupError) -> String {
    match error {
        GroupError::Empty => "empty",
        GroupError::TooManyMembers { .. } => "too_many_members",
        GroupError::TooManyGroups { .. } => "too_many_groups",
        GroupError::Closed => "closed",
        _ => "unknown",
    }
    .to_owned()
}
