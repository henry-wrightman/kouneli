//! Runs a fixture's check against its working copy.

use std::path::Path;
use std::process::Command;

use super::{Fixture, hooks, prepare};
use crate::ctx::Ctx;
use crate::metadata::cargo;
use crate::report::Report;

/// Fixtures that run cargo tools put their bad code in this crate.
const PROBE_CRATE: &str = "kouneli-types";
const TAIL_LINES: usize = 15;

struct Outcome {
    rejected: bool,
    /// The check failed to run (an `Err`), as opposed to reporting problems.
    errored: bool,
    output: String,
}

/// The unmodified copy must pass every check, so fixtures can't pass by accident.
pub fn baseline(work: &Path, online: bool) -> Result<(), String> {
    let dir = work.join("baseline");
    for check in crate::CHECKS {
        fail_if_rejected(check, &in_process(check, &dir, false, None))?;
    }
    for tool in ["clippy", "fmt", "rustdoc", "test"] {
        fail_if_rejected(tool, &cargo_tool(tool, &dir)?)?;
    }
    hooks::baseline(&dir)?;
    fail_if_rejected("deny", &deny(&dir, online)?)
}

fn fail_if_rejected(what: &str, outcome: &Outcome) -> Result<(), String> {
    if outcome.rejected {
        let output = tail(&outcome.output);
        return Err(format!(
            "the unmodified repository fails {what}, so fixtures can't be trusted:\n{output}"
        ));
    }
    Ok(())
}

pub fn run_fixture(work: &Path, fixture: &Fixture, online: bool) -> Result<(), String> {
    let dir = prepare::work_dir(work, fixture);
    if fixture.kind == "pr-size" {
        git_snapshot(&dir)?;
    }
    prepare::apply(fixture, &dir)?;
    let outcome = match fixture.kind.as_str() {
        "clippy" | "fmt" | "rustdoc" | "test" => cargo_tool(&fixture.kind, &dir)?,
        "deny" => deny(&dir, online)?,
        "hook" => {
            let (rejected, output) = hooks::outcome(&dir, fixture)?;
            Outcome {
                rejected,
                errored: false,
                output,
            }
        }
        "pr-size" => in_process("size", &dir, false, Some("HEAD")),
        check => in_process(check, &dir, fixture.flag("require_tests"), None),
    };
    if outcome.errored && !fixture.flag("expect_error") {
        return Err(format!(
            "the check errored instead of reporting: {}",
            tail(&outcome.output)
        ));
    }
    if !outcome.rejected {
        return Err("not rejected".to_owned());
    }
    if !outcome.output.contains(fixture.expect()) {
        let output = tail(&outcome.output);
        return Err(format!(
            "rejected, but the output lacks `{}`:\n{output}",
            fixture.expect()
        ));
    }
    Ok(())
}

fn in_process(check: &str, dir: &Path, require_tests: bool, base: Option<&str>) -> Outcome {
    let flags = vec!["--offline".to_owned()];
    let ctx = Ctx::new(
        dir.to_path_buf(),
        flags,
        require_tests,
        base.map(str::to_owned),
    );
    let mut report = Report::default();
    match crate::run_check(check, &ctx, &mut report) {
        Ok(()) => Outcome {
            rejected: !report.is_clean(),
            errored: false,
            output: report.render(),
        },
        Err(err) => Outcome {
            rejected: true,
            errored: true,
            output: err,
        },
    }
}

/// Runs a cargo tool on the copy. Each copy gets its own target directory:
/// cargo treats every copy of a crate as the same unit and would otherwise
/// replay a cached result.
fn cargo_tool(tool: &str, dir: &Path) -> Result<Outcome, String> {
    let mut cmd = Command::new(cargo());
    match tool {
        "clippy" => cmd.args(["clippy", "--all-targets"]),
        "rustdoc" => cmd
            .args(["doc", "--no-deps"])
            .env("RUSTDOCFLAGS", "-D warnings"),
        "test" => cmd.arg("test"),
        "fmt" => cmd.args(["fmt", "--all", "--check"]),
        other => return Err(format!("unknown cargo tool `{other}`")),
    };
    cmd.arg("--manifest-path").arg(dir.join("Cargo.toml"));
    if tool != "fmt" {
        cmd.args(["--offline", "-p", PROBE_CRATE])
            .arg("--target-dir")
            .arg(dir.join("target"));
    }
    if tool == "clippy" {
        cmd.args(["--", "-D", "warnings"]);
    }
    run(cmd)
}

/// Offline runs skip advisories, which need the advisory database.
fn deny(dir: &Path, online: bool) -> Result<Outcome, String> {
    let mut cmd = Command::new(cargo());
    cmd.arg("deny");
    if !online {
        cmd.arg("--offline");
    }
    cmd.arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .arg("check");
    if !online {
        cmd.args(["bans", "licenses", "sources"]);
    }
    run(cmd)
}

fn run(mut cmd: Command) -> Result<Outcome, String> {
    cmd.env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS");
    let out = cmd
        .output()
        .map_err(|e| format!("cannot run {cmd:?}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let output = format!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
    Ok(Outcome {
        rejected: !out.status.success(),
        errored: false,
        output,
    })
}

/// Commits the unmodified copy so the PR size check has a base.
fn git_snapshot(dir: &Path) -> Result<(), String> {
    let identity = ["-c", "user.name=xtask", "-c", "user.email=xtask@invalid"];
    let commit = [
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "base",
    ];
    let steps: [Vec<&str>; 3] = [
        vec!["init", "--quiet"],
        vec!["add", "--all"],
        identity.iter().chain(commit.iter()).copied().collect(),
    ];
    for args in steps {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(dir).args(&args);
        let outcome = run(cmd)?;
        if outcome.rejected {
            return Err(format!("git {} failed: {}", args.join(" "), outcome.output));
        }
    }
    Ok(())
}

fn tail(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    let skip = lines.len().saturating_sub(TAIL_LINES);
    lines
        .iter()
        .skip(skip)
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
}
