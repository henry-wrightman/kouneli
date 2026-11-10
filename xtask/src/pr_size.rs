//! PR size limit, run as part of check-size when `--base` is given.

use std::path::Path;
use std::process::Command;

use crate::ctx::Ctx;
use crate::report::Report;

const CHECK: &str = "size";

/// Temporary scaffolding limit set by the human on 2026-11-10, while Phase 0
/// scaffolding moves fast and one person reviews everything. Ask before changing.
pub const MAX_PR_LINES: usize = 5_000;

/// Generated files that don't count towards PR size.
const IGNORED: [&str; 1] = ["Cargo.lock"];

/// One line of `git diff --numstat`.
#[derive(Debug, PartialEq)]
pub enum Change {
    Lines(usize),
    /// Git reported the file as binary (`-`), which `.gitattributes` can force.
    Binary(String),
}

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    let Some(base) = &ctx.base else { return Ok(()) };
    let merge_base = git(ctx, &["merge-base", base, "HEAD"])?;
    let merge_base = merge_base.trim();
    let flags = [
        "diff",
        "--numstat",
        "--no-renames",
        "--no-textconv",
        "--no-ext-diff",
    ];
    let numstat = git(ctx, &[flags.as_slice(), &[merge_base]].concat())?;
    let mut total = 0_usize;
    for change in changes(&numstat) {
        let lines = match change {
            Change::Lines(lines) => lines,
            Change::Binary(rel) => binary_lines(ctx, merge_base, &rel),
        };
        total = total.saturating_add(lines);
    }
    for rel in git(ctx, &["ls-files", "--others", "--exclude-standard"])?.lines() {
        if !IGNORED.contains(&rel) {
            total = total.saturating_add(line_count(&ctx.path(rel)));
        }
    }
    if total > MAX_PR_LINES {
        let message = format!("{total} changed lines; PRs must stay within {MAX_PR_LINES}");
        report.add(CHECK, format!("diff against {base}"), message);
    }
    Ok(())
}

/// A file git calls binary counts as all of its lines, before and after.
fn binary_lines(ctx: &Ctx, merge_base: &str, rel: &str) -> usize {
    let before = git(ctx, &["cat-file", "-p", &format!("{merge_base}:{rel}")])
        .map(|text| text.matches('\n').count())
        .unwrap_or(0);
    before.saturating_add(line_count(&ctx.path(rel)))
}

/// Lines in a file, read as bytes so non-UTF-8 files still count. A file
/// that can't be read counts as one line per 80 bytes.
fn line_count(path: &Path) -> usize {
    match std::fs::read(path) {
        Ok(bytes) => {
            let newlines = bytes.iter().filter(|b| **b == b'\n').count();
            newlines.max(usize::from(!bytes.is_empty()))
        }
        Err(_) => std::fs::metadata(path)
            .ok()
            .and_then(|m| usize::try_from(m.len() / 80).ok())
            .unwrap_or(1),
    }
}

/// Parses `git diff --numstat`, skipping ignored files.
pub fn changes(numstat: &str) -> Vec<Change> {
    numstat
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (added, deleted, path) = (parts.next()?, parts.next()?, parts.next()?);
            if IGNORED.contains(&path) {
                return None;
            }
            match (added.parse::<usize>(), deleted.parse::<usize>()) {
                (Ok(added), Ok(deleted)) => Some(Change::Lines(added.saturating_add(deleted))),
                _ => Some(Change::Binary(path.to_owned())),
            }
        })
        .collect()
}

fn git(ctx: &Ctx, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(&ctx.root)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {} failed: {stderr}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{Change, changes};

    #[test]
    fn parses_counts_binaries_and_skips_the_lockfile() {
        let numstat = "10\t2\tsrc/a.rs\n-\t-\timage.png\n500\t500\tCargo.lock\n3\t0\tREADME.md\n";
        let parsed = changes(numstat);
        let expected = [
            Change::Lines(12),
            Change::Binary("image.png".to_owned()),
            Change::Lines(3),
        ];
        assert_eq!(parsed, expected);
    }
}
