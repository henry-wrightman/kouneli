//! check-fixtures (Phase 0 checklist item 8): each fixture in `xtask/fixtures`
//! is one deliberately bad change, and its check must reject it.
//!
//! Layout: `xtask/fixtures/<kind>/<name>/fixture.toml`, plus an optional
//! `files/` tree copied over the repository copy. `<kind>` is one of the
//! in-process checks (`arch`, `lints`, `size`, `trace`, `docs`,
//! `release-deps`, `ci`, `owners`), `pr-size`, a cargo tool (`clippy`, `fmt`,
//! `rustdoc`, `test`), `deny`, or `hook` (a guard hook in `.claude/hooks`,
//! given a tool call as `input`, must block it). Stub crates shared by
//! fixtures live in `xtask/fixtures/_stubs`.
//!
//! Each fixture runs against a fresh copy of the repository. The unmodified
//! copy must pass every check first; otherwise a fixture could "fail" for
//! the wrong reason. A fixture passes only if its check fails with output
//! containing the fixture's `expect` text.

mod exec;
mod hooks;
mod prepare;

use std::fs;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::ctx;

pub const FIXTURES_DIR: &str = "xtask/fixtures";
const STUBS_DIR: &str = "_stubs";
const KINDS: [&str; 15] = [
    "arch",
    "lints",
    "size",
    "pr-size",
    "trace",
    "docs",
    "release-deps",
    "ci",
    "owners",
    "clippy",
    "fmt",
    "rustdoc",
    "test",
    "deny",
    "hook",
];
const KEYS: [&str; 14] = [
    "description",
    "expect",
    "online",
    "require_tests",
    "expect_error",
    "rename",
    "remove",
    "symlink",
    "append",
    "replace",
    "generate",
    "hook",
    "input",
    "stdin",
];

pub struct Fixture {
    /// `<kind>/<name>`.
    pub name: String,
    pub kind: String,
    pub dir: PathBuf,
    pub spec: Table,
}

impl Fixture {
    pub fn expect(&self) -> &str {
        self.spec
            .get("expect")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    pub fn flag(&self, key: &str) -> bool {
        self.spec.get(key).and_then(Value::as_bool).unwrap_or(false)
    }
}

pub fn run(repo: &Path, online: bool) -> Result<bool, String> {
    let fixtures = discover(repo)?;
    let work = repo.join("target/xtask-fixtures");
    prepare::reset(&work)?;
    prepare::copy_tree(
        &repo.join(FIXTURES_DIR).join(STUBS_DIR),
        &work.join("stubs"),
    )?;
    prepare::copy_repo(repo, &work.join("baseline"))?;
    exec::baseline(&work, online)?;
    let (mut passed, mut failed, mut skipped) = (0_usize, 0_usize, 0_usize);
    for fixture in &fixtures {
        if fixture.flag("online") && !online {
            skipped = skipped.saturating_add(1);
            println!("skip  {} (needs --online)", fixture.name);
            continue;
        }
        let copied = prepare::copy_repo(repo, &prepare::work_dir(&work, fixture));
        match copied.and_then(|()| exec::run_fixture(&work, fixture, online)) {
            Ok(()) => passed = passed.saturating_add(1),
            Err(why) => {
                failed = failed.saturating_add(1);
                println!("FAIL  {}: {why}", fixture.name);
            }
        }
    }
    println!("xtask: {passed} fixtures rejected as expected, {failed} not, {skipped} skipped");
    Ok(failed == 0)
}

fn discover(repo: &Path) -> Result<Vec<Fixture>, String> {
    let mut fixtures = Vec::new();
    for kind_dir in subdirs(&repo.join(FIXTURES_DIR))? {
        let kind = dir_name(&kind_dir);
        if kind == STUBS_DIR {
            continue;
        }
        if !KINDS.contains(&kind.as_str()) {
            return Err(format!(
                "unknown fixture kind `{kind}`; expected one of {}",
                KINDS.join(", ")
            ));
        }
        for dir in subdirs(&kind_dir)? {
            fixtures.push(load(&kind, dir)?);
        }
    }
    if fixtures.is_empty() {
        return Err("no fixtures found".to_owned());
    }
    Ok(fixtures)
}

fn load(kind: &str, dir: PathBuf) -> Result<Fixture, String> {
    let name = format!("{kind}/{}", dir_name(&dir));
    let spec = ctx::read_toml(&dir.join("fixture.toml"))?;
    if let Some(key) = spec.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("fixture {name}: unknown key `{key}`"));
    }
    for key in ["description", "expect"] {
        if spec
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(format!("fixture {name}: `{key}` is required"));
        }
    }
    Ok(Fixture {
        name,
        kind: kind.to_owned(),
        dir,
        spec,
    })
}

fn subdirs(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    let mut dirs = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| format!("cannot list {}: {e}", dir.display()))?
            .path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn dir_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}
