//! Kouneli harness checks, run with `cargo xtask <command>` (see the justfile).
//!
//! Dev-only: no shipped Kouneli crate may depend on this crate or on the crates
//! it uses (`check-release-deps` enforces that).

mod arch;
mod bindgen;
mod ci;
mod ctx;
mod docs;
mod fixtures;
mod lint_attrs;
mod lint_config;
mod macro_tokens;
mod metadata;
mod owners;
mod pr_size;
mod release_deps;
mod report;
mod size;
mod spec_table;
mod third_party;
mod trace;
mod vectors;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use ctx::Ctx;
use report::Report;

const USAGE: &str =
    "usage: cargo xtask <command> [--root DIR] [--base REF|auto] [--require-tests] [--online]
       cargo run -p xtask --features bindgen -- bindgen --library FILE --out DIR [--language kotlin|swift] [--config uniffi.toml]

commands:
  check-arch          crate set and dependency edges match spec §3; third-party crates stay where the decisions put them
  check-lints         lint opt-in, lint configuration and lint exceptions
  check-size          file, function and crate size limits; PR size with --base
  check-trace         invariants name tests that exist (and some test, with --require-tests)
  check-docs          crate docs and relative Markdown links
  check-release-deps  no test-only crate is reachable from a shipped crate
  check-ci            workflows pin actions by SHA, set permissions, avoid pull_request_target
  check-owners        protected paths and crates that need a human merge have code owners
  check-all           all of the above
  check-fixtures      every fixture in xtask/fixtures is rejected by its check
  bindgen             Kotlin or Swift for kouneli-ffi from its built library (ADR 0006)
  vectors-json        the API vectors as JSON, for the Kotlin runner (ADR 0008): --out FILE";

/// The in-process checks, in the order `check-all` runs them.
pub const CHECKS: [&str; 8] = [
    "arch",
    "lints",
    "size",
    "trace",
    "docs",
    "release-deps",
    "ci",
    "owners",
];

#[derive(Default)]
struct Args {
    command: String,
    root: Option<PathBuf>,
    base: Option<String>,
    require_tests: bool,
    online: bool,
    library: Option<PathBuf>,
    out: Option<PathBuf>,
    language: Option<String>,
    config: Option<PathBuf>,
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("xtask: {err}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<bool, String> {
    let args = parse_args(std::env::args().skip(1))?;
    if args.command == "vectors-json" {
        let out = args.out.ok_or("vectors-json needs --out")?;
        let root = args.root.map_or_else(repo_root, Ok)?;
        return vectors::run(&root, &out).map(|()| true);
    }
    if args.command == "bindgen" {
        let library = args.library.ok_or("bindgen needs --library")?;
        let out = args.out.ok_or("bindgen needs --out")?;
        let language = args.language.as_deref().unwrap_or("kotlin");
        return bindgen::run(&library, &out, language, args.config.as_deref()).map(|()| true);
    }
    let root = match args.root {
        Some(root) => root,
        None => repo_root()?,
    };
    if args.command == "check-fixtures" {
        return fixtures::run(&root, args.online);
    }
    let names = selected_checks(&args.command)?;
    let base = resolve_base(&root, args.base)?;
    let ctx = Ctx::new(root, vec!["--locked".to_owned()], args.require_tests, base);
    let mut report = Report::default();
    for name in names {
        run_check(name, &ctx, &mut report)?;
    }
    report.print();
    Ok(report.is_clean())
}

/// Runs one in-process check by name. Used by the CLI and by the fixtures.
pub fn run_check(name: &str, ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    match name {
        "arch" => arch::check(ctx, report),
        "lints" => {
            lint_config::check(ctx, report)?;
            lint_attrs::check(ctx, report)
        }
        "size" => size::check(ctx, report),
        "trace" => trace::check(ctx, report),
        "docs" => docs::check(ctx, report),
        "release-deps" => release_deps::check(ctx, report),
        "ci" => ci::check(ctx, report),
        "owners" => owners::check(ctx, report),
        other => Err(format!("unknown check `{other}`")),
    }
}

fn selected_checks(command: &str) -> Result<Vec<&'static str>, String> {
    if command == "check-all" {
        return Ok(CHECKS.to_vec());
    }
    let wanted = command.strip_prefix("check-").unwrap_or_default();
    CHECKS
        .iter()
        .find(|name| **name == wanted)
        .map(|name| vec![*name])
        .ok_or_else(|| format!("unknown command `{command}`\n\n{USAGE}"))
}

fn parse_args(mut raw: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut args = Args::default();
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "--root" => args.root = Some(PathBuf::from(value(&mut raw, "--root")?)),
            "--base" => args.base = Some(value(&mut raw, "--base")?),
            "--require-tests" => args.require_tests = true,
            "--online" => args.online = true,
            "--library" => args.library = Some(PathBuf::from(value(&mut raw, "--library")?)),
            "--out" => args.out = Some(PathBuf::from(value(&mut raw, "--out")?)),
            "--language" => args.language = Some(value(&mut raw, "--language")?),
            "--config" => args.config = Some(PathBuf::from(value(&mut raw, "--config")?)),
            "-h" | "--help" => return Err(USAGE.to_owned()),
            _ if args.command.is_empty() && !arg.starts_with('-') => args.command = arg,
            _ => return Err(format!("unexpected argument `{arg}`\n\n{USAGE}")),
        }
    }
    if args.command.is_empty() {
        return Err(USAGE.to_owned());
    }
    Ok(args)
}

fn value(raw: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    raw.next().ok_or_else(|| format!("{flag} needs a value"))
}

fn repo_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "cannot find the repository root".to_owned())
}

/// `--base auto` measures PR size against `origin/main` when it exists.
fn resolve_base(root: &Path, base: Option<String>) -> Result<Option<String>, String> {
    if base.as_deref() != Some("auto") {
        return Ok(base);
    }
    let found = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "--quiet", "origin/main"])
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if found.status.success() {
        return Ok(Some("origin/main".to_owned()));
    }
    if std::env::var_os("CI").is_some() {
        return Err(
            "--base auto: origin/main is missing; CI must fetch it so PR size is checked"
                .to_owned(),
        );
    }
    eprintln!("xtask: no origin/main, skipping the PR size check");
    Ok(None)
}
