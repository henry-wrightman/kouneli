//! check-lints, configuration half: every crate opts into the workspace lints,
//! the lint levels and clippy.toml are not weakened, and nothing overrides them.

use toml::{Table, Value};

use crate::ctx::{self, Ctx};
use crate::metadata;
use crate::report::Report;

const CHECK: &str = "lints";

/// Rust lints and the exact level each must have.
const RUST_LINTS: [(&str, &str); 2] = [
    ("unsafe_code", "forbid"),
    ("unfulfilled_lint_expectations", "deny"),
];

/// Clippy lints that must be `deny` or `forbid` (agent guide hard rules 3 and 8).
const CLIPPY_LINTS: [&str; 16] = [
    "unwrap_used",
    "expect_used",
    "panic",
    "todo",
    "unimplemented",
    "unreachable",
    "indexing_slicing",
    "string_slice",
    "arithmetic_side_effects",
    "as_conversions",
    "dbg_macro",
    "allow_attributes_without_reason",
    "allow_attributes",
    "too_many_lines",
    "disallowed_methods",
    "disallowed_types",
];

const MAX_FN_LINES_SETTING: i64 = 50;

/// Unbounded channel constructors that clippy.toml must ban (spec §2).
const BANNED_METHODS: [&str; 7] = [
    "std::sync::mpsc::channel",
    "tokio::sync::mpsc::unbounded_channel",
    "futures_channel::mpsc::unbounded",
    "futures::channel::mpsc::unbounded",
    "crossbeam_channel::unbounded",
    "flume::unbounded",
    "async_channel::unbounded",
];

/// The only table allowed in `.cargo/config.toml`; build settings could switch lints off.
const CARGO_CONFIG_KEYS: [&str; 1] = ["alias"];

/// The only alias allowed. Aliases can shadow cargo subcommands, so another
/// alias named `clippy`, `fmt` or `deny` could switch the whole gate off.
const XTASK_ALIAS: (&str, &str) = ("xtask", "run --quiet --package xtask --");

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    check_opt_in(ctx, report)?;
    let root = ctx::read_toml(&ctx.path("Cargo.toml"))?;
    check_levels(&root, report);
    check_entries(&root, report);
    check_clippy_config(ctx, report)?;
    check_cargo_config(ctx, report)?;
    for link in ctx::symlinks(ctx)? {
        let message = "symbolic link; the checks don't follow links, so none are allowed";
        report.add(CHECK, ctx.rel(&link), message);
    }
    Ok(())
}

/// Every workspace lint entry must be deny or forbid with no priority. An
/// `allow` or `warn` entry, or a lint group with a higher priority, would
/// override the denies above.
fn check_entries(root: &Table, report: &mut Report) {
    let tools = root
        .get("workspace")
        .and_then(|w| w.get("lints"))
        .and_then(Value::as_table);
    for (tool, lints) in tools.into_iter().flatten() {
        for (name, entry) in lints.as_table().into_iter().flatten() {
            let lint = if tool == "rust" {
                name.clone()
            } else {
                format!("{tool}::{name}")
            };
            let level = entry
                .as_str()
                .or_else(|| entry.get("level").and_then(Value::as_str));
            if !matches!(level, Some("deny" | "forbid")) {
                let message = format!(
                    "workspace lint `{lint}` is set to {}; only deny or forbid are allowed",
                    level.unwrap_or("nothing")
                );
                report.add(CHECK, "Cargo.toml", message);
            }
            if entry
                .get("priority")
                .is_some_and(|p| p.as_integer() != Some(0))
            {
                let message = format!(
                    "workspace lint `{lint}` sets a priority, which could override other lints"
                );
                report.add(CHECK, "Cargo.toml", message);
            }
        }
    }
}

fn check_opt_in(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    for pkg in metadata::load(ctx, false)?.members {
        let manifest = ctx::read_toml(&pkg.manifest)?;
        let opted_in = manifest
            .get("lints")
            .and_then(|l| l.get("workspace"))
            .and_then(Value::as_bool);
        if opted_in != Some(true) {
            let message = "does not opt into the workspace lints (`[lints] workspace = true`)";
            report.add(CHECK, ctx.rel(&pkg.manifest), message);
        }
    }
    Ok(())
}

fn check_levels(root: &Table, report: &mut Report) {
    let lints = root.get("workspace").and_then(|w| w.get("lints"));
    let rust = lints.and_then(|l| l.get("rust"));
    for (name, level) in RUST_LINTS {
        if level_of(rust, name) != Some(level) {
            report.add(
                CHECK,
                "Cargo.toml",
                format!("workspace lint `{name}` must be {level}"),
            );
        }
    }
    let clippy = lints.and_then(|l| l.get("clippy"));
    for name in CLIPPY_LINTS {
        if !matches!(level_of(clippy, name), Some("deny" | "forbid")) {
            report.add(
                CHECK,
                "Cargo.toml",
                format!("workspace lint `clippy::{name}` must be deny or forbid"),
            );
        }
    }
}

/// A lint's level, written either as `name = "deny"` or `name = { level = "deny", ... }`.
fn level_of<'a>(table: Option<&'a Value>, name: &str) -> Option<&'a str> {
    let entry = table?.get(name)?;
    entry
        .as_str()
        .or_else(|| entry.get("level").and_then(Value::as_str))
}

fn check_clippy_config(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    for path in ctx::files_named(ctx, &["clippy.toml", ".clippy.toml"])? {
        let rel = ctx.rel(&path);
        if rel != "clippy.toml" {
            report.add(
                CHECK,
                rel,
                "extra clippy config; it replaces the root clippy.toml for its crate",
            );
        }
    }
    let path = ctx.path("clippy.toml");
    if !path.is_file() {
        report.add(CHECK, "clippy.toml", "missing");
        return Ok(());
    }
    let config = ctx::read_toml(&path)?;
    let threshold = config
        .get("too-many-lines-threshold")
        .and_then(Value::as_integer);
    if !threshold.is_some_and(|t| t <= MAX_FN_LINES_SETTING) {
        let message =
            format!("too-many-lines-threshold must be set and at most {MAX_FN_LINES_SETTING}");
        report.add(CHECK, "clippy.toml", message);
    }
    let banned = banned_paths(&config);
    for method in BANNED_METHODS
        .iter()
        .filter(|m| !banned.contains(&(**m).to_owned()))
    {
        report.add(
            CHECK,
            "clippy.toml",
            format!("disallowed-methods must ban `{method}`"),
        );
    }
    Ok(())
}

fn banned_paths(config: &Table) -> Vec<String> {
    let entries = config.get("disallowed-methods").and_then(Value::as_array);
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            entry
                .as_str()
                .or_else(|| entry.get("path").and_then(Value::as_str))
        })
        .map(str::to_owned)
        .collect()
}

fn check_cargo_config(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    for path in ctx::files_named(ctx, &["config", "config.toml"])? {
        let in_cargo_dir = path
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n == ".cargo");
        if !in_cargo_dir {
            continue;
        }
        let rel = ctx.rel(&path);
        let Ok(config) = ctx::read_toml(&path) else {
            report.add(CHECK, rel, "unreadable `.cargo` config");
            continue;
        };
        for key in config
            .keys()
            .filter(|k| !CARGO_CONFIG_KEYS.contains(&k.as_str()))
        {
            report.add(
                CHECK,
                rel.clone(),
                format!("`.cargo` config may only set [alias]; found `{key}`"),
            );
        }
        check_aliases(&config, &rel, report);
    }
    Ok(())
}

fn check_aliases(config: &Table, rel: &str, report: &mut Report) {
    let aliases = config.get("alias").and_then(Value::as_table);
    for (name, value) in aliases.into_iter().flatten() {
        if (name.as_str(), value.as_str()) != (XTASK_ALIAS.0, Some(XTASK_ALIAS.1)) {
            let (expected_name, expected) = XTASK_ALIAS;
            let message = format!(
                "alias `{name}` is not allowed; the only alias is {expected_name} = \"{expected}\""
            );
            report.add(CHECK, rel.to_owned(), message);
        }
    }
}
