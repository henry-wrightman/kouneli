//! The repository being checked, and file discovery within it.

use std::fs;
use std::path::{Path, PathBuf};

/// Paths, relative to the root, that are never scanned: build output, version
/// control, agent configuration and worktrees, and the deliberately bad fixtures.
const SKIPPED: [&str; 4] = ["target", ".git", ".claude", "xtask/fixtures"];

pub struct Ctx {
    pub root: PathBuf,
    /// Extra `cargo metadata` flags: `--locked` for the repository, `--offline` for fixture copies.
    pub cargo_flags: Vec<String>,
    /// Require every invariant to name at least one test.
    pub require_tests: bool,
    /// Git ref to measure PR size against; `None` skips that check.
    pub base: Option<String>,
}

impl Ctx {
    pub fn new(
        root: PathBuf,
        cargo_flags: Vec<String>,
        require_tests: bool,
        base: Option<String>,
    ) -> Self {
        Self {
            root,
            cargo_flags,
            require_tests,
            base,
        }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// `path` relative to the root, with forward slashes.
    pub fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

pub fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

pub fn read_toml(path: &Path) -> Result<toml::Table, String> {
    read(path)?
        .parse::<toml::Table>()
        .map_err(|e| format!("cannot parse {}: {e}", path.display()))
}

/// Every file under the root with the given extension, sorted.
pub fn files_with_ext(ctx: &Ctx, ext: &str) -> Result<Vec<PathBuf>, String> {
    files_with_ext_in(ctx, &ctx.root, ext)
}

/// Every file under `dir` with the given extension, sorted.
pub fn files_with_ext_in(ctx: &Ctx, dir: &Path, ext: &str) -> Result<Vec<PathBuf>, String> {
    files_matching(ctx, dir, &|path| path.extension().is_some_and(|e| e == ext))
}

/// Every file under the root whose file name is one of `names`, sorted.
pub fn files_named(ctx: &Ctx, names: &[&str]) -> Result<Vec<PathBuf>, String> {
    files_matching(ctx, &ctx.root, &|path| {
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| names.contains(&n))
    })
}

/// Every symbolic link under the root, sorted. The walker doesn't follow
/// links, so `check-lints` rejects them.
pub fn symlinks(ctx: &Ctx) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    walk(ctx, &ctx.root, &mut |path, is_link| {
        if is_link {
            found.push(path.to_path_buf());
        }
    })?;
    found.sort();
    Ok(found)
}

pub fn files_matching(
    ctx: &Ctx,
    dir: &Path,
    keep: &dyn Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    walk(ctx, dir, &mut |path, is_link| {
        if !is_link && keep(path) {
            found.push(path.to_path_buf());
        }
    })?;
    found.sort();
    Ok(found)
}

/// Visits every file and symbolic link under `dir`, skipping `SKIPPED`.
fn walk(ctx: &Ctx, dir: &Path, visit: &mut dyn FnMut(&Path, bool)) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        if kind.is_dir() && !SKIPPED.contains(&ctx.rel(&path).as_str()) {
            walk(ctx, &path, visit)?;
        } else if kind.is_file() || kind.is_symlink() {
            visit(&path, kind.is_symlink());
        }
    }
    Ok(())
}
