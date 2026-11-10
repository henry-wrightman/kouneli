//! check-ci: GitHub Actions configuration stays pinned and least-privileged.
//!
//! Every YAML file under `.github` (workflows and local composite actions)
//! is read line by line, skipping comments and `run:` script bodies:
//!
//! - every action is used in the plain form `uses: owner/repo@<40-hex SHA>`
//!   (Phase 0 checklist item 2); any other line mentioning `uses` is
//!   rejected, so flow mappings and quoted keys can't hide an unpinned action;
//! - workflows declare top-level `permissions:`, and nothing uses `write-all`;
//! - no `pull_request_target` or `workflow_run` triggers, which run with
//!   secrets on code from forks;
//! - no backslash escapes outside scripts, which could spell any of the above.
//!
//! Gitleaks config files are rejected too: they can silence the secret scan,
//! so only a human may add one.

use std::path::Path;

use crate::ctx::{self, Ctx};
use crate::report::Report;

const CHECK: &str = "ci";
const GITHUB_DIR: &str = ".github";
const WORKFLOWS: &str = ".github/workflows/";
const SHA_LEN: usize = 40;
const FORBIDDEN: [(&str, &str); 3] = [
    (
        "pull_request_target",
        "runs with secrets on code from forks; use `pull_request`",
    ),
    (
        "workflow_run",
        "runs with secrets after untrusted workflows; not allowed",
    ),
    (
        "write-all",
        "grants every permission; list the few the job needs",
    ),
];
const GITLEAKS_CONFIG: [&str; 2] = [".gitleaks.toml", ".gitleaksignore"];

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    for path in ctx::files_named(ctx, &GITLEAKS_CONFIG)? {
        let message = "gitleaks config can silence the secret scan; only a human may add one";
        report.add(CHECK, ctx.rel(&path), message);
    }
    let dir = ctx.path(GITHUB_DIR);
    if !dir.is_dir() {
        return Ok(());
    }
    let yaml = ctx::files_matching(ctx, &dir, &|path| {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        matches!(ext.as_deref(), Some("yml" | "yaml"))
    })?;
    for path in yaml {
        check_file(ctx, &path, report)?;
    }
    Ok(())
}

fn check_file(ctx: &Ctx, path: &Path, report: &mut Report) -> Result<(), String> {
    let text = ctx::read(path)?;
    let rel = ctx.rel(path);
    let is_workflow = rel.starts_with(WORKFLOWS);
    if is_workflow && !text.lines().any(|line| line.starts_with("permissions:")) {
        report.add(
            CHECK,
            rel.clone(),
            "no top-level `permissions:`; set the least the jobs need",
        );
    }
    for (number, line) in config_lines(&text) {
        for problem in line_problems(line) {
            report.add(CHECK, format!("{rel}:{number}"), problem);
        }
    }
    Ok(())
}

/// Lines that are configuration, with 1-based numbers: comments, blank
/// lines and the bodies of `run:` scripts are left out.
pub fn config_lines(text: &str) -> Vec<(usize, &str)> {
    let mut lines = Vec::new();
    let mut script_indent: Option<usize> = None;
    for (index, line) in text.lines().enumerate() {
        let indent = line.len().saturating_sub(line.trim_start().len());
        let trimmed = line.trim();
        if let Some(block) = script_indent {
            if trimmed.is_empty() || indent > block {
                continue;
            }
            script_indent = None;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let key = trimmed.strip_prefix("- ").unwrap_or(trimmed);
        if let Some(value) = key.strip_prefix("run:") {
            if value.trim_start().starts_with(['|', '>']) {
                script_indent = Some(indent);
            }
            continue;
        }
        lines.push((index.saturating_add(1), line));
    }
    lines
}

pub fn line_problems(line: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for (word, why) in FORBIDDEN {
        if line.contains(word) {
            problems.push(format!("`{word}` {why}"));
        }
    }
    if line.contains('\\') {
        problems.push("backslash escapes aren't allowed outside `run:` scripts".to_owned());
    }
    if has_word(line, "uses") {
        match uses_value(line) {
            Some(action) if is_pinned(action) => {}
            Some(action) => {
                problems.push(format!("`{action}` must be pinned to a full commit SHA"))
            }
            None => {
                problems.push("write actions in the plain `uses: owner/repo@<sha>` form".to_owned())
            }
        }
    }
    problems
}

/// Whether `word` appears in `line` with no identifier characters around it.
fn has_word(line: &str, word: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    line.match_indices(word).any(|(start, _)| {
        let before = line.get(..start).and_then(|s| s.chars().next_back());
        let after = line
            .get(start.saturating_add(word.len())..)
            .and_then(|s| s.chars().next());
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

/// The value of a `uses:` key in the plain form, without quotes or a trailing comment.
pub fn uses_value(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let trimmed = trimmed.strip_prefix("- ").unwrap_or(trimmed);
    let value = trimmed.strip_prefix("uses: ")?;
    let value = value.split(" #").next().unwrap_or(value).trim();
    Some(value.trim_matches(|c| c == '"' || c == '\''))
}

/// Local actions are fine; remote ones need `@<40 hex>`, and Docker images a digest.
pub fn is_pinned(action: &str) -> bool {
    if action.starts_with("./") {
        return true;
    }
    if let Some(image) = action.strip_prefix("docker://") {
        return image.contains("@sha256:");
    }
    action
        .rsplit_once('@')
        .is_some_and(|(_, rev)| rev.len() == SHA_LEN && rev.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::{config_lines, is_pinned, line_problems};

    const SHA: &str = "3d3c42e5aac5ba805825da76410c181273ba90b1";

    #[test]
    fn accepts_plain_pinned_uses() {
        let line = format!("      - uses: actions/checkout@{SHA} # v7.0.1");
        assert!(line_problems(&line).is_empty());
        assert!(line_problems("        uses: ./.github/actions/setup").is_empty());
    }

    #[test]
    fn rejects_unpinned_and_disguised_uses() {
        for line in [
            "      - uses: actions/checkout@v7",
            "      - {uses: actions/checkout@v4}",
            "      - \"uses\": actions/checkout@v4",
            "      - uses : actions/checkout@v4",
        ] {
            assert_eq!(line_problems(line).len(), 1, "{line}");
        }
        assert!(is_pinned(&format!("a/b@{SHA}")));
        assert!(!is_pinned("actions/checkout@3d3c42e"));
        assert!(!is_pinned("docker://alpine:3"));
    }

    #[test]
    fn rejects_dangerous_triggers_permissions_and_escapes() {
        assert!(!line_problems("permissions: write-all").is_empty());
        assert!(!line_problems("  workflow_run:").is_empty());
        assert!(!line_problems("  \"pull_request\\x5ftarget\":").is_empty());
    }

    #[test]
    fn skips_comments_and_run_scripts() {
        let text = "# uses: x@v1\njobs:\n  a:\n    steps:\n      - run: |\n          echo uses: x@v1\n      - run: echo uses\n      - uses: a/b@v1\n";
        let lines: Vec<usize> = config_lines(text).into_iter().map(|(n, _)| n).collect();
        assert_eq!(lines, [2, 3, 4, 8]);
    }
}
