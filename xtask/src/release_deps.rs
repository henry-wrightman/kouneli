//! check-release-deps: no test-only crate is reachable from a shipped crate
//! through normal or build dependencies.
//!
//! Test-only crates are `ami-sim`, `xtask`, and every crate that `deny.toml`
//! approves with a reason starting "xtask only".

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use toml::Value;

use crate::ctx::{self, Ctx};
use crate::metadata::{self, Metadata};
use crate::report::Report;

const CHECK: &str = "release-deps";
const TEST_ONLY: [&str; 2] = ["ami-sim", "xtask"];
const XTASK_ONLY_REASON: &str = "xtask only";

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    let test_only = test_only_crates(ctx)?;
    let meta = metadata::load(ctx, true)?;
    for id in &meta.member_ids {
        let Some(name) = meta.names.get(id) else {
            continue;
        };
        if test_only.contains(name) {
            continue;
        }
        if let Some(chain) = path_to_test_only(&meta, id, &test_only) {
            let last = chain.last().cloned().unwrap_or_default();
            let message = format!("ships with test-only crate {last}: {}", chain.join(" -> "));
            report.add(CHECK, format!("crate {name}"), message);
        }
    }
    Ok(())
}

fn test_only_crates(ctx: &Ctx) -> Result<BTreeSet<String>, String> {
    let deny = ctx::read_toml(&ctx.path("deny.toml"))?;
    let mut set: BTreeSet<String> = TEST_ONLY.iter().map(|name| (*name).to_owned()).collect();
    let allow = deny
        .get("bans")
        .and_then(|b| b.get("allow"))
        .and_then(Value::as_array);
    for entry in allow.into_iter().flatten() {
        let reason = entry
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let spec = entry.get("crate").and_then(Value::as_str);
        if let (true, Some(spec)) = (reason.starts_with(XTASK_ONLY_REASON), spec) {
            set.insert(spec.split('@').next().unwrap_or(spec).to_owned());
        }
    }
    Ok(set)
}

/// Breadth-first search over normal and build edges; returns the crate names
/// on the path from `start` to the first test-only crate found.
fn path_to_test_only(
    meta: &Metadata,
    start: &str,
    targets: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let mut seen = BTreeSet::from([start]);
    let mut queue = VecDeque::from([start]);
    while let Some(id) = queue.pop_front() {
        for next in meta.release_edges.get(id).into_iter().flatten() {
            if !seen.insert(next.as_str()) {
                continue;
            }
            parent.insert(next.as_str(), id);
            if meta
                .names
                .get(next)
                .is_some_and(|name| targets.contains(name))
            {
                return Some(chain(meta, &parent, next));
            }
            queue.push_back(next.as_str());
        }
    }
    None
}

fn chain(meta: &Metadata, parent: &BTreeMap<&str, &str>, end: &str) -> Vec<String> {
    let mut ids = vec![end];
    let mut current = end;
    while let Some(previous) = parent.get(current) {
        ids.push(previous);
        current = previous;
    }
    ids.iter()
        .rev()
        .map(|id| {
            meta.names
                .get(*id)
                .cloned()
                .unwrap_or_else(|| (*id).to_owned())
        })
        .collect()
}
