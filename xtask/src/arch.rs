//! check-arch: the workspace crates and their Kouneli dependencies match spec §3,
//! third-party crates stay in the crates the decisions name (`third_party`),
//! and no manifest swaps an approved crate for other code.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use toml::{Table, Value};

use crate::ctx::{self, Ctx};
use crate::metadata::{self, DepKind, Metadata};
use crate::report::Report;
use crate::spec_table::{self, CrateRule};
use crate::third_party;

const CHECK: &str = "arch";
/// The harness crate: in the workspace, outside the §3 table.
const HARNESS: &str = "xtask";
/// Any crate may use the simulator in its tests (dev-dependencies only).
const SIM: &str = "kouneli-sim";
/// Any crate may run the API vectors in its tests (dev-dependencies only, D142).
const VECTORS: &str = "kouneli-vectors";

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    let rules = spec_table::load(ctx)?;
    let meta = metadata::load(ctx)?;
    check_members(&rules, &meta, report);
    check_edges(&rules, &meta, report);
    third_party::check(&meta, report);
    check_paths(&meta, report);
    check_layout(ctx, &meta, report);
    check_overrides(ctx, &meta, report)
}

/// Each crate lives in `crates/<name>` (the harness in `xtask`), so budgets
/// and test lookups that go by directory can't be dodged by renaming one.
fn check_layout(ctx: &Ctx, meta: &Metadata, report: &mut Report) {
    for pkg in &meta.members {
        let rel = if pkg.name == HARNESS {
            HARNESS.to_owned()
        } else {
            format!("crates/{}", pkg.name)
        };
        let same = match (fs::canonicalize(&pkg.dir), fs::canonicalize(ctx.path(&rel))) {
            (Ok(actual), Ok(expected)) => actual == expected,
            _ => false,
        };
        if !same {
            report.add(
                CHECK,
                format!("crate {}", pkg.name),
                format!("must live in {rel}/"),
            );
        }
    }
}

fn check_members(rules: &[CrateRule], meta: &Metadata, report: &mut Report) {
    let expected: BTreeSet<&str> = rules
        .iter()
        .map(|r| r.name.as_str())
        .chain([HARNESS])
        .collect();
    let actual: BTreeSet<&str> = meta.members.iter().map(|p| p.name.as_str()).collect();
    for name in actual.difference(&expected) {
        report.add(
            CHECK,
            format!("crate {name}"),
            "workspace crate is not in the spec §3 crate table",
        );
    }
    for name in expected.difference(&actual) {
        report.add(
            CHECK,
            format!("crate {name}"),
            "spec §3 crate is missing from the workspace",
        );
    }
}

fn check_edges(rules: &[CrateRule], meta: &Metadata, report: &mut Report) {
    let members: BTreeSet<&str> = meta.members.iter().map(|p| p.name.as_str()).collect();
    for pkg in &meta.members {
        let rule = rules.iter().find(|r| r.name == pkg.name);
        let internal = pkg
            .deps
            .iter()
            .filter(|d| members.contains(d.name.as_str()) || is_kouneli(&d.name));
        for dep in internal {
            if let Some(problem) = edge_problem(&pkg.name, rule, &dep.name, dep.kind) {
                report.add(CHECK, format!("{} -> {}", pkg.name, dep.name), problem);
            }
        }
    }
}

fn is_kouneli(name: &str) -> bool {
    name.starts_with("kouneli-") || name == "kounelid"
}

fn edge_problem(from: &str, rule: Option<&CrateRule>, to: &str, kind: DepKind) -> Option<String> {
    if to == HARNESS {
        return Some(format!("nothing may depend on {HARNESS}"));
    }
    if from == HARNESS {
        return None;
    }
    // A crate missing from the table is already reported by `check_members`.
    let rule = rule?;
    let allowed = rule.allowed.iter().any(|a| a == to)
        || (kind == DepKind::Dev && (to == SIM || to == VECTORS));
    let listed = if rule.allowed.is_empty() {
        "none".to_owned()
    } else {
        rule.allowed.join(", ")
    };
    (!allowed)
        .then(|| format!("{from} may not depend on {to} ({kind:?}); spec §3 allows: {listed}"))
}

/// Path dependencies must be workspace crates. A path elsewhere could serve
/// unreviewed code under an approved crate name, which cargo-deny can't see.
fn check_paths(meta: &Metadata, report: &mut Report) {
    let dirs: Vec<&Path> = meta.members.iter().map(|p| p.dir.as_path()).collect();
    for pkg in &meta.members {
        for dep in &pkg.deps {
            if dep
                .path
                .as_deref()
                .is_some_and(|path| !dirs.contains(&path))
            {
                report.add(
                    CHECK,
                    format!("{} -> {}", pkg.name, dep.name),
                    "path dependency outside the workspace crates; use an approved registry crate",
                );
            }
        }
    }
}

fn check_overrides(ctx: &Ctx, meta: &Metadata, report: &mut Report) -> Result<(), String> {
    let mut manifests = vec![ctx.path("Cargo.toml")];
    manifests.extend(meta.members.iter().map(|p| p.manifest.clone()));
    for manifest in manifests {
        let table = ctx::read_toml(&manifest)?;
        for key in ["patch", "replace"] {
            if table.contains_key(key) {
                let message =
                    format!("`[{key}]` swaps approved crates for other code and is not allowed");
                report.add(CHECK, ctx.rel(&manifest), message);
            }
        }
        for problem in target_path_problems(&table) {
            report.add(CHECK, ctx.rel(&manifest), problem);
        }
    }
    Ok(())
}

/// Targets must use the standard layout: a custom `path` or build script
/// could compile files the checks never look at.
fn target_path_problems(manifest: &Table) -> Vec<String> {
    let mut problems = Vec::new();
    for key in ["lib", "bin", "test", "bench", "example"] {
        let targets: Vec<&Value> = match manifest.get(key) {
            Some(Value::Array(list)) => list.iter().collect(),
            Some(single) => vec![single],
            None => Vec::new(),
        };
        if targets.iter().any(|t| t.get("path").is_some()) {
            problems.push(format!(
                "custom target path in `[{key}]`; use the standard src/ layout"
            ));
        }
    }
    let build = manifest.get("package").and_then(|p| p.get("build"));
    if build.is_some_and(|b| b.as_str() != Some("build.rs") && b.as_bool() != Some(false)) {
        problems.push("custom build script path; use build.rs".to_owned());
    }
    problems
}
