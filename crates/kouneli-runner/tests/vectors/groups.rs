//! The vectors' group steps (spec §12, ADR 0011): `define_group`,
//! `forget_group` and `send_group`, as `spec/vectors/README.md` defines them.

use std::collections::BTreeMap;

use kouneli_core::{Aspect, GroupError, GroupId};
use toml::Value;

use super::{Harness, Sent, Step, class, kind, only, payload, string};

/// Groups by the names a case gives them: their ids, and the aspect and
/// member nodes they were defined with.
#[derive(Default)]
pub struct Groups {
    ids: BTreeMap<String, GroupId>,
    lists: BTreeMap<String, (Aspect, Vec<String>)>,
}

impl Groups {
    /// The id `group` was first defined with.
    fn id(&self, group: &str, at: &str) -> GroupId {
        *self
            .ids
            .get(group)
            .unwrap_or_else(|| panic!("{at}: group {group:?} was never defined"))
    }
}

/// The step for a group op, or `None` for another op.
pub fn parse(op: &str, step: &Value) -> Option<Step> {
    let field = |name: &str| string(&step[name]);
    let names = |name: &str| step[name].as_array().unwrap().iter().map(string).collect();
    let expect = || match &step["expect"] {
        Value::String(ok) if ok == "ok" => Ok(()),
        other => Err(string(&other["error"])),
    };
    Some(match op {
        "define_group" => {
            only(
                step,
                &["op", "node", "group", "aspect", "members", "expect"],
            );
            Step::DefineGroup {
                node: field("node"),
                group: field("group"),
                aspect: Aspect::new(&field("aspect")).unwrap(),
                members: names("members"),
                expect: expect(),
            }
        }
        "forget_group" => {
            only(step, &["op", "node", "group"]);
            Step::ForgetGroup {
                node: field("node"),
                group: field("group"),
            }
        }
        "send_group" => {
            let fields = ["op", "from", "group", "class", "payload", "tried", "expect"];
            only(step, &fields);
            Step::SendGroup {
                from: field("from"),
                group: field("group"),
                class: class(&field("class")),
                payload: payload(&step["payload"]),
                tried: names("tried"),
                expect: expect(),
            }
        }
        _ => return None,
    })
}

/// Runs one group step.
pub fn run(
    step: &Step,
    harness: &mut impl Harness,
    groups: &mut Groups,
    sent: &mut Sent,
    at: &str,
) {
    match step {
        Step::DefineGroup {
            node,
            group,
            aspect,
            members,
            expect,
        } => {
            let destinations: Vec<_> = members
                .iter()
                .map(|m| harness.destination(m, aspect))
                .collect();
            let defined = harness.define_group(node, &destinations);
            let result = defined.as_ref().map(|_| ()).map_err(group_kind);
            assert_eq!(&result, expect, "{at}");
            if let Ok(id) = defined {
                let first = *groups.ids.entry(group.clone()).or_insert(id);
                assert_eq!(id, first, "{at}: every node derives the same group");
                groups
                    .lists
                    .insert(group.clone(), (aspect.clone(), members.clone()));
            }
        }
        Step::ForgetGroup { node, group } => harness.forget_group(node, &groups.id(group, at)),
        Step::SendGroup { .. } => send(step, harness, groups, sent, at),
        _ => {}
    }
}

fn send(step: &Step, harness: &mut impl Harness, groups: &Groups, sent: &mut Sent, at: &str) {
    let Step::SendGroup {
        from,
        group,
        class,
        payload,
        tried,
        expect,
    } = step
    else {
        return;
    };
    let (aspect, members) = groups
        .lists
        .get(group)
        .unwrap_or_else(|| panic!("{at}: group {group:?} was never defined"));
    let by_destination: BTreeMap<_, _> = members
        .iter()
        .map(|member| (harness.destination(member, aspect), member.clone()))
        .collect();
    let others = members.iter().filter(|member| *member != from);
    let smallest = others.map(|member| {
        let to = harness.destination(member, aspect);
        harness.max_payload(from, &to)
    });
    let bytes = payload.bytes(smallest.min().unwrap_or(0));
    let result = harness.send_group(from, &groups.id(group, at), *class, bytes.clone());
    let mut got: Vec<String> = Vec::new();
    if let Ok(results) = &result {
        for (to, ok) in results {
            let member = by_destination
                .get(to)
                .unwrap_or_else(|| panic!("{at}: the receipt names a non-member {to}"))
                .clone();
            assert!(ok, "{at}: the send to member {member} failed");
            sent.insert(
                (member.clone(), aspect.to_string(), payload.byte),
                bytes.len(),
            );
            got.push(member);
        }
    }
    got.sort();
    let mut expected = tried.clone();
    expected.sort();
    assert_eq!(got, expected, "{at}: the members tried");
    assert_eq!(&result.map(|_| ()).map_err(|e| kind(&e)), expect, "{at}");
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
