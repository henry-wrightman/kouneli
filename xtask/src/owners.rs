//! check-owners: the lists of what only a human may change or merge agree.
//!
//! - Every path in `xtask/protected-paths.txt` has an owner in `CODEOWNERS`,
//!   and every owned path outside `crates/` is in that list, or under a
//!   directory in it.
//! - Every crate is in one row of the agent guide's merge table, and has an
//!   owner if that row needs a human.
//! - `CODEOWNERS` stays plain: paths from the root without wildcards, and the
//!   same owners on every line. On GitHub the last line that matches a file
//!   wins, so otherwise a later line could take a path from its owner.

use std::fs;

use crate::ctx::{self, Ctx};
use crate::report::Report;

const CHECK: &str = "owners";
const LIST: &str = "xtask/protected-paths.txt";
const OWNERS: &str = ".github/CODEOWNERS";
const GUIDE: &str = "AGENTS.md";
const TABLE_HEADING: &str = "## Autonomy";
/// The one answer in the merge table that doesn't need a human.
const AGENT_MERGES: &str = "Agent, after CI passes";
const SECTIONS: [&str; 2] = ["[always]", "[after-lock]"];
/// Owned but not protected: agents may change it, and a human merges it.
const OWNED_ONLY: [&str; 1] = ["/Cargo.lock"];

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    let lines = owner_lines(&ctx::read(&ctx.path(OWNERS))?);
    let listed = protected_paths(&ctx::read(&ctx.path(LIST))?)?;
    let table = merge_table(&ctx::read(&ctx.path(GUIDE))?)?;
    check_lines(&lines, report);
    check_list(ctx, &lines, &listed, report);
    check_crates(&crates(ctx)?, &table, &lines, report);
    Ok(())
}

/// Every line is plain and names the same owners as the first.
fn check_lines(lines: &[OwnerLine], report: &mut Report) {
    for line in lines {
        let pattern = &line.pattern;
        if !pattern.strip_prefix('/').is_some_and(is_plain) {
            let message =
                format!("`{pattern}` must be a plain path from the root, such as `/docs/`");
            report.add(CHECK, OWNERS, message);
        }
        if line.owners.is_empty() {
            report.add(CHECK, OWNERS, format!("`{pattern}` names no owner"));
        } else if let Some(bad) = line.owners.iter().find(|owner| !is_owner(owner)) {
            let message = format!("`{bad}` isn't an owner; write `@name` or `@org/team`");
            report.add(CHECK, OWNERS, message);
        } else if lines.first().is_some_and(|l| l.owners != line.owners) {
            let message = format!("`{pattern}` must have the same owners as every other line");
            report.add(CHECK, OWNERS, message);
        }
    }
}

/// The protected list and the owned paths outside `crates/` match.
fn check_list(ctx: &Ctx, lines: &[OwnerLine], listed: &[String], report: &mut Report) {
    for path in listed {
        if !is_owned(lines, path) {
            let message = format!("protected path `{path}` ({LIST}) has no owner");
            report.add(CHECK, OWNERS, message);
        }
        let on_disk = ctx.path(path);
        if on_disk.exists() && on_disk.is_dir() != path.ends_with('/') {
            let message = format!("`{path}` must end in `/` if it is a directory, and only then");
            report.add(CHECK, LIST, message);
        }
    }
    for line in lines {
        let pattern = line.pattern.as_str();
        let known = pattern.starts_with("/crates/")
            || OWNED_ONLY.contains(&pattern)
            || listed.iter().any(|path| is_within(pattern, path));
        if !known {
            let message = format!("`{pattern}` is owned ({OWNERS}) but isn't in this list");
            report.add(CHECK, LIST, message);
        }
    }
}

/// Each crate is in one row of the merge table, and owned if a human merges it.
fn check_crates(names: &[String], table: &[Row], lines: &[OwnerLine], report: &mut Report) {
    for name in names {
        let rows: Vec<bool> = table
            .iter()
            .filter(|row| row.crates.contains(name))
            .map(|row| row.human)
            .collect();
        match rows.as_slice() {
            [human] if *human && !is_owned(lines, &format!("crates/{name}/")) => {
                let message = format!("crate `{name}` needs a human merge but has no owner");
                report.add(CHECK, OWNERS, message);
            }
            [_] => {}
            _ => {
                let message =
                    format!("crate `{name}` must be in exactly one row of the merge table");
                report.add(CHECK, GUIDE, message);
            }
        }
    }
}

struct OwnerLine {
    pattern: String,
    owners: Vec<String>,
}

fn owner_lines(text: &str) -> Vec<OwnerLine> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split('#').next()?.split_whitespace();
            Some(OwnerLine {
                pattern: words.next()?.to_owned(),
                owners: words.map(str::to_owned).collect(),
            })
        })
        .collect()
}

/// `@name` or `@org/team`.
fn is_owner(word: &str) -> bool {
    word.strip_prefix('@').is_some_and(|name| {
        name.split('/').count() <= 2
            && name.split('/').all(|part| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
    })
}

/// A path from the root as git writes it: no leading slash, wildcards, escapes,
/// spaces, or parts that are empty, `.` or `..`. It may end in a slash.
fn is_plain(path: &str) -> bool {
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    path.strip_suffix('/')
        .unwrap_or(path)
        .split('/')
        .all(|part| !matches!(part, "" | "." | "..") && part.chars().all(is_name))
}

/// Whether a `CODEOWNERS` pattern is the listed path, or under it if that is a
/// directory. A pattern that covers more than the listed path isn't.
fn is_within(pattern: &str, listed: &str) -> bool {
    pattern.strip_prefix('/').is_some_and(|path| {
        path.trim_end_matches('/') == listed.trim_end_matches('/')
            || (listed.ends_with('/') && path.starts_with(listed))
    })
}

fn is_owned(lines: &[OwnerLine], path: &str) -> bool {
    lines.iter().any(|line| covers(&line.pattern, path))
}

/// Whether a plain `CODEOWNERS` pattern covers all of `path`.
fn covers(pattern: &str, path: &str) -> bool {
    pattern
        .strip_prefix('/')
        .filter(|pattern| is_plain(pattern))
        .is_some_and(|pattern| {
            path.strip_prefix(pattern).is_some_and(|rest| {
                pattern.ends_with('/') || rest.is_empty() || rest.starts_with('/')
            })
        })
}

/// Every path in the list, whichever section it is in.
fn protected_paths(text: &str) -> Result<Vec<String>, String> {
    let mut sections: Vec<(&str, Vec<String>)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            sections.push((line, Vec::new()));
        } else if !is_plain(line) {
            return Err(format!("{LIST}: `{line}` isn't a plain path from the root"));
        } else if let Some((_, paths)) = sections.last_mut() {
            paths.push(line.to_owned());
        } else {
            return Err(format!("{LIST}: `{line}` comes before any section"));
        }
    }
    let names: Vec<&str> = sections.iter().map(|(name, _)| *name).collect();
    if names != SECTIONS || sections.iter().any(|(_, paths)| paths.is_empty()) {
        let wanted = SECTIONS.join(" and ");
        return Err(format!(
            "{LIST}: needs {wanted}, in that order, with paths in each"
        ));
    }
    Ok(sections.into_iter().flat_map(|(_, paths)| paths).collect())
}

struct Row {
    crates: Vec<String>,
    human: bool,
}

/// The rows of the agent guide's merge table.
fn merge_table(guide: &str) -> Result<Vec<Row>, String> {
    let rows: Vec<Row> = guide
        .lines()
        .skip_while(|line| line.trim_end() != TABLE_HEADING)
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(table_row)
        .collect();
    if rows.is_empty() {
        return Err(format!("{GUIDE}: no merge table under `{TABLE_HEADING}`"));
    }
    Ok(rows)
}

/// `| names in backticks | who can merge |`. Any answer but [`AGENT_MERGES`]
/// counts as needing a human.
fn table_row(line: &str) -> Option<Row> {
    let mut cells = line.strip_prefix('|')?.split('|').map(str::trim);
    let (paths, who) = (cells.next()?, cells.next()?);
    if who == "Who can merge" || who.starts_with('-') {
        return None;
    }
    let names = paths.split('`').skip(1).step_by(2);
    Some(Row {
        crates: names.map(str::to_owned).collect(),
        human: who != AGENT_MERGES,
    })
}

/// The name of every directory in `crates/`, sorted.
fn crates(ctx: &Ctx) -> Result<Vec<String>, String> {
    let dir = ctx.path("crates");
    let fail = |e| format!("cannot list {}: {e}", dir.display());
    let mut names = Vec::new();
    for entry in fs::read_dir(&dir).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        if entry.path().is_dir() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::{check_lines, covers, is_owner, is_plain, is_within};
    use super::{merge_table, owner_lines, protected_paths};
    use crate::report::Report;

    #[test]
    fn an_owned_path_covers_no_more_than_the_listed_one() {
        for pattern in ["/xtask/", "/xtask", "/xtask/src/"] {
            assert!(is_within(pattern, "xtask/"), "{pattern}");
        }
        for listed in ["xtask/scripts/", "xtask/protected-paths.txt", "spec/"] {
            assert!(!is_within("/xtask/", listed), "{listed}");
        }
        assert!(!is_within("/justfile.bak", "justfile"));
    }

    #[test]
    fn a_plain_path_has_one_spelling() {
        for good in ["spec/", ".github/x.y", "android/gradlew.bat"] {
            assert!(is_plain(good), "{good}");
        }
        for bad in [
            "", "/", "/a", "./a", "a//b", "a/../b", "a//", "a b", "a*", "a\\b",
        ] {
            assert!(!is_plain(bad), "{bad}");
        }
    }

    #[test]
    fn a_pattern_covers_its_path_and_what_is_under_it() {
        for (pattern, path) in [
            ("/spec/", "spec/"),
            ("/android/", "android/gradle/"),
            ("/justfile", "justfile"),
            ("/xtask", "xtask/"),
        ] {
            assert!(covers(pattern, path), "{pattern} {path}");
        }
        for (pattern, path) in [
            ("/spec/kouneli-spec.md", "spec/"),
            ("/crates/kouneli-wire/", "crates/kouneli-wire-extra/"),
            ("/android/gradle", "android/gradle.properties"),
            ("/", "spec/"),
            ("spec/", "spec/"),
            ("*", "justfile"),
            ("/android/*", "android/gradlew"),
        ] {
            assert!(!covers(pattern, path), "{pattern} {path}");
        }
    }

    #[test]
    fn only_plain_lines_with_the_same_owners_pass() {
        let problems = |text: &str| {
            let mut report = Report::default();
            check_lines(&owner_lines(text), &mut report);
            report.render().lines().count()
        };
        assert_eq!(problems("# note\n/a/ @x # why\n\n/b @x\n"), 0);
        for later in [
            "* @x",
            "*.rs @x",
            "a/ @x",
            "/** @x",
            "/a/ @y",
            "/a/",
            "/a/ # @x",
            "/a/ @x @y",
            "/a/ x @x",
            "/a/ @",
        ] {
            assert_eq!(problems(&format!("/a/ @x\n{later}\n")), 1, "{later}");
        }
    }

    #[test]
    fn an_owner_is_a_name_or_a_team() {
        assert!(is_owner("@a-b") && is_owner("@org/team_1"));
        for bad in ["@", "a", "a@b.c", "@a/", "@a/b/c", "@a@b"] {
            assert!(!is_owner(bad), "{bad}");
        }
    }

    #[test]
    fn a_malformed_list_is_refused() {
        let good = "# c\n[always]\nspec/\n[after-lock]\nxtask/\n";
        let paths = Ok(vec!["spec/".into(), "xtask/".into()]);
        assert_eq!(protected_paths(good), paths);
        for bad in [
            "",
            "a\n[always]\nspec/\n[after-lock]\nb\n",
            "[always]\nspec/\n",
            "[always]\nspec/\n[later]\nxtask/\n",
            "[always]\n[after-lock]\nxtask/\n",
            "[always]\n/spec/\n[after-lock]\nxtask/\n",
            "[always]\nspec*\n[after-lock]\nxtask/\n",
            "[always]\nspec/\t#x\n[after-lock]\nxtask/\n",
        ] {
            assert!(protected_paths(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_merge_table_ends_with_its_section() {
        let guide = "## Autonomy\n\n| Paths | Who can merge |\n| --- | --- |\n| Docs, `a` | Agent, after CI passes |\n| `b`, `c` | Agent review, then a human |\n\n## Next\n| `d` | Human |\n";
        let rows = merge_table(guide).unwrap_or_default();
        let read: Vec<_> = rows.iter().map(|r| (r.crates.join(" "), r.human)).collect();
        assert_eq!(read, [("a".to_owned(), false), ("b c".to_owned(), true)]);
        assert!(merge_table("## Next\n").is_err());
    }
}
