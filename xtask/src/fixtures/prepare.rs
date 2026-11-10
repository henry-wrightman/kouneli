//! Builds a fixture's working copy: a copy of the repository with the
//! fixture's change applied.

use std::fs;
use std::path::{Path, PathBuf};

use toml::Value;

use super::{FIXTURES_DIR, Fixture};

/// Never copied: build output, version control, agent worktrees and the
/// fixtures themselves. The guard hooks in `.claude/hooks` are copied, so
/// hook fixtures run against them.
const NOT_COPIED: [&str; 4] = ["target", ".git", ".claude/worktrees", FIXTURES_DIR];

pub fn reset(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| format!("cannot clear {}: {e}", dir.display()))?;
    }
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))
}

/// Copies the repository to `dest`, leaving out `NOT_COPIED`.
pub fn copy_repo(repo: &Path, dest: &Path) -> Result<(), String> {
    copy_filtered(repo, repo, dest)
}

/// Copies a whole directory tree.
pub fn copy_tree(from: &Path, dest: &Path) -> Result<(), String> {
    copy_filtered(from, from, dest)
}

fn copy_filtered(root: &Path, from: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    let entries = fs::read_dir(from).map_err(|e| format!("cannot list {}: {e}", from.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot list {}: {e}", from.display()))?
            .path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let target = dest.join(path.file_name().unwrap_or_default());
        if NOT_COPIED.contains(&rel.as_str()) {
            continue;
        }
        if path.is_dir() {
            copy_filtered(root, &path, &target)?;
        } else if path.is_file() {
            fs::copy(&path, &target).map_err(|e| format!("cannot copy {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

/// Applies the fixture's change to `dest`: `rename`, `remove`, the `files/`
/// overlay, `symlink`, `replace`, `append` and `generate`, in that order.
pub fn apply(fixture: &Fixture, dest: &Path) -> Result<(), String> {
    for entry in tables(fixture, "rename")? {
        let (from, to) = pair(fixture, entry, "from", "to")?;
        fs::rename(dest.join(from), dest.join(to))
            .map_err(|e| format!("cannot rename {from}: {e}"))?;
    }
    for rel in strings(fixture, "remove")? {
        remove(&dest.join(rel))?;
    }
    let overlay = fixture.dir.join("files");
    if overlay.is_dir() {
        copy_tree(&overlay, dest)?;
    }
    for entry in tables(fixture, "symlink")? {
        let (link, target) = pair(fixture, entry, "link", "target")?;
        symlink(target, &dest.join(link))?;
    }
    for entry in tables(fixture, "replace")? {
        replace(fixture, dest, entry)?;
    }
    if let Some(append) = fixture.spec.get("append").and_then(Value::as_table) {
        for (rel, text) in append {
            let text = text
                .as_str()
                .ok_or_else(|| format!("fixture {}: append text must be a string", fixture.name))?;
            let path = dest.join(rel);
            let existing = fs::read_to_string(&path).unwrap_or_default();
            write(&path, &format!("{existing}{text}"))?;
        }
    }
    for entry in tables(fixture, "generate")? {
        generate(fixture, dest, entry)?;
    }
    Ok(())
}

fn replace(fixture: &Fixture, dest: &Path, entry: &Value) -> Result<(), String> {
    let field = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("fixture {}: replace needs `{key}`", fixture.name))
    };
    let path = dest.join(field("file")?);
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let from = field("from")?;
    if !text.contains(from) {
        return Err(format!(
            "fixture {}: `{from}` not found in {}",
            fixture.name,
            field("file")?
        ));
    }
    write(&path, &text.replacen(from, field("to")?, 1))
}

/// Writes `lines` copies of `text` (default `// filler`) to `file`.
fn generate(fixture: &Fixture, dest: &Path, entry: &Value) -> Result<(), String> {
    let file = entry.get("file").and_then(Value::as_str);
    let lines = entry
        .get("lines")
        .and_then(Value::as_integer)
        .and_then(|n| usize::try_from(n).ok());
    let (Some(file), Some(lines)) = (file, lines) else {
        return Err(format!(
            "fixture {}: generate needs `file` and `lines`",
            fixture.name
        ));
    };
    let text = entry
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("// filler");
    write(&dest.join(file), &format!("{text}\n").repeat(lines))
}

/// Two string fields of a table entry.
fn pair<'a>(
    fixture: &Fixture,
    entry: &'a Value,
    a: &str,
    b: &str,
) -> Result<(&'a str, &'a str), String> {
    let field = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("fixture {}: needs `{key}`", fixture.name))
    };
    Ok((field(a)?, field(b)?))
}

#[cfg(unix)]
fn symlink(target: &str, link: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(target, link)
        .map_err(|e| format!("cannot link {}: {e}", link.display()))
}

#[cfg(not(unix))]
fn symlink(_target: &str, link: &Path) -> Result<(), String> {
    Err(format!(
        "symlink fixtures need a Unix host ({})",
        link.display()
    ))
}

fn remove(path: &Path) -> Result<(), String> {
    let result = if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    result.map_err(|e| format!("cannot remove {}: {e}", path.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn strings<'a>(fixture: &'a Fixture, key: &str) -> Result<Vec<&'a str>, String> {
    tables(fixture, key)?
        .iter()
        .map(|v| {
            v.as_str()
                .ok_or_else(|| format!("fixture {}: `{key}` must list strings", fixture.name))
        })
        .collect()
}

fn tables<'a>(fixture: &'a Fixture, key: &str) -> Result<&'a [Value], String> {
    match fixture.spec.get(key) {
        None => Ok(&[]),
        Some(value) => value
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| format!("fixture {}: `{key}` must be a list", fixture.name)),
    }
}

/// The working copy for a fixture: `<work>/<kind>--<name>`.
pub fn work_dir(work: &Path, fixture: &Fixture) -> PathBuf {
    work.join(fixture.name.replace('/', "--"))
}
