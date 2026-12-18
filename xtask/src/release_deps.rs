//! check-release-deps: no test-only crate is reachable from a shipped crate
//! through normal or build dependencies.
//!
//! Test-only crates are `kouneli-sim`, `kouneli-vectors`, `xtask`, and every
//! crate that `deny.toml`
//! approves with a reason starting "xtask only".
//!
//! Each shipped crate is resolved on its own, with all its features, as it
//! is when built alone: a feature that only xtask turns on doesn't count.
//! Proc macros aren't followed, since they run in the compiler and nothing
//! from them or their dependencies ships.

use std::collections::BTreeSet;
use std::process::Command;

use toml::Value;

use crate::ctx::{self, Ctx};
use crate::metadata;
use crate::report::Report;

const CHECK: &str = "release-deps";
const TEST_ONLY: [&str; 3] = ["kouneli-sim", "kouneli-vectors", "xtask"];
const XTASK_ONLY_REASON: &str = "xtask only";
const EDGES: &str = "normal,build,no-proc-macro";

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    let test_only = test_only_crates(ctx)?;
    for pkg in metadata::load(ctx)?.members {
        if test_only.contains(&pkg.name) {
            continue;
        }
        let shipped = names(&tree(ctx, &pkg.name)?);
        for found in shipped.intersection(&test_only) {
            let message = format!(
                "ships with test-only crate {found}; see `cargo tree -p {} -i {found} \
                 --all-features --target all -e {EDGES}`",
                pkg.name
            );
            report.add(CHECK, format!("crate {}", pkg.name), message);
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

/// `cargo tree` for one crate: every package it builds into what ships.
fn tree(ctx: &Ctx, krate: &str) -> Result<String, String> {
    let out = Command::new(metadata::cargo())
        .args(["tree", "--manifest-path"])
        .arg(ctx.path("Cargo.toml"))
        .args(&ctx.cargo_flags)
        .args([
            "-p",
            krate,
            "--all-features",
            "--target",
            "all",
            "-e",
            EDGES,
        ])
        .args(["--prefix", "none", "--format", "{p}"])
        .output()
        .map_err(|e| format!("cannot run cargo tree: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo tree -p {krate} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("cargo tree output is not UTF-8: {e}"))
}

/// Package names from `cargo tree --prefix none --format {p}`, where each
/// line is `name vX.Y.Z`, perhaps followed by a path or `(*)`.
fn names(tree: &str) -> BTreeSet<String> {
    tree.lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_the_start_of_each_line() {
        let tree = "kouneli-ffi v0.0.0 (/repo/crates/kouneli-ffi)\n\
                    uniffi v0.32.2\n\
                    anyhow v1.0.104 (*)\n\n";
        let expected: BTreeSet<String> = ["kouneli-ffi", "anyhow", "uniffi"]
            .map(str::to_owned)
            .into();
        assert_eq!(names(tree), expected);
    }
}
