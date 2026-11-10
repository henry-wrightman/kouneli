//! Reads the workspace through `cargo metadata`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::ctx::Ctx;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DepKind {
    Normal,
    Dev,
    Build,
}

pub struct Dep {
    pub name: String,
    pub kind: DepKind,
    pub path: Option<PathBuf>,
}

pub struct Package {
    pub name: String,
    pub dir: PathBuf,
    pub manifest: PathBuf,
    pub deps: Vec<Dep>,
}

pub struct Metadata {
    /// Workspace members, sorted by name.
    pub members: Vec<Package>,
    pub member_ids: Vec<String>,
    /// Package id to package name, for every package cargo reported.
    pub names: BTreeMap<String, String>,
    /// Package id to the ids it reaches by normal or build edges. Empty unless resolved.
    pub release_edges: BTreeMap<String, Vec<String>>,
}

pub fn cargo() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned())
}

/// Loads the workspace. `resolve` also loads the resolved dependency graph.
pub fn load(ctx: &Ctx, resolve: bool) -> Result<Metadata, String> {
    let json = run(ctx, resolve)?;
    let member_ids = strings(field(&json, "workspace_members")?)?;
    let mut names = BTreeMap::new();
    let mut members = Vec::new();
    for pkg in array(&json, "packages")? {
        names.insert(text(pkg, "id")?, text(pkg, "name")?);
        if member_ids.contains(&text(pkg, "id")?) {
            members.push(package(pkg)?);
        }
    }
    members.sort_by(|a, b| a.name.cmp(&b.name));
    let release_edges = if resolve {
        release_edges(&json)?
    } else {
        BTreeMap::new()
    };
    Ok(Metadata {
        members,
        member_ids,
        names,
        release_edges,
    })
}

fn run(ctx: &Ctx, resolve: bool) -> Result<Value, String> {
    let mut cmd = Command::new(cargo());
    cmd.args(["metadata", "--format-version=1", "--manifest-path"])
        .arg(ctx.path("Cargo.toml"));
    cmd.args(&ctx.cargo_flags);
    if resolve {
        // Optional dependencies behind features must be in the graph too.
        cmd.arg("--all-features");
    } else {
        cmd.arg("--no-deps");
    }
    let out = cmd
        .output()
        .map_err(|e| format!("cannot run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo metadata failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("cargo metadata output is not JSON: {e}"))
}

fn package(pkg: &Value) -> Result<Package, String> {
    let manifest = PathBuf::from(text(pkg, "manifest_path")?);
    let dir = manifest
        .parent()
        .map(Path::to_path_buf)
        .ok_or("manifest path has no directory")?;
    let deps = array(pkg, "dependencies")?
        .iter()
        .map(dependency)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Package {
        name: text(pkg, "name")?,
        dir,
        manifest,
        deps,
    })
}

fn dependency(dep: &Value) -> Result<Dep, String> {
    let kind = match dep.get("kind").and_then(Value::as_str) {
        None => DepKind::Normal,
        Some("dev") => DepKind::Dev,
        Some("build") => DepKind::Build,
        Some(other) => return Err(format!("unknown dependency kind `{other}`")),
    };
    let path = dep.get("path").and_then(Value::as_str).map(PathBuf::from);
    Ok(Dep {
        name: text(dep, "name")?,
        kind,
        path,
    })
}

fn release_edges(json: &Value) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut edges = BTreeMap::new();
    for node in array(field(json, "resolve")?, "nodes")? {
        let mut targets = Vec::new();
        for dep in array(node, "deps")? {
            let kinds = array(dep, "dep_kinds")?;
            let dev_only = kinds
                .iter()
                .all(|k| k.get("kind").and_then(Value::as_str) == Some("dev"));
            if kinds.is_empty() || !dev_only {
                targets.push(text(dep, "pkg")?);
            }
        }
        edges.insert(text(node, "id")?, targets);
    }
    Ok(edges)
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value
        .get(key)
        .ok_or_else(|| format!("cargo metadata: missing `{key}`"))
}

fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    field(value, key)?
        .as_array()
        .ok_or_else(|| format!("cargo metadata: `{key}` is not a list"))
}

fn text(value: &Value, key: &str) -> Result<String, String> {
    field(value, key)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("cargo metadata: `{key}` is not a string"))
}

fn strings(value: &Value) -> Result<Vec<String>, String> {
    let list = value.as_array().ok_or("cargo metadata: expected a list")?;
    list.iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "cargo metadata: expected strings".to_owned())
        })
        .collect()
}
