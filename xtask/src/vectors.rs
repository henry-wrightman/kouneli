//! `cargo xtask vectors-json --out FILE`: the API vectors in
//! `spec/vectors/api` as one JSON document, for runners in other languages,
//! such as the Kotlin one (ADR 0008). Each file becomes its table with a
//! `file` key added, in name order. The TOML stays the source; the JSON is
//! written to a build directory, never committed.

use std::fs;
use std::path::Path;

use serde_json::Value as Json;
use toml::Value;

const VECTORS: &str = "spec/vectors/api";

/// Writes every vector file under `root` to `out` as JSON.
pub fn run(root: &Path, out: &Path) -> Result<(), String> {
    let dir = root.join(VECTORS);
    let mut files: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| format!("vectors-json: cannot read {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("vectors-json: no vectors in {}", dir.display()));
    }
    let mut all = Vec::new();
    for path in &files {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("vectors-json: cannot read {}: {e}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        all.push(file_json(name, &text)?);
    }
    let json = serde_json::to_string_pretty(&Json::Array(all))
        .map_err(|e| format!("vectors-json: {e}"))?;
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("vectors-json: {e}"))?;
    }
    fs::write(out, json).map_err(|e| format!("vectors-json: cannot write {}: {e}", out.display()))
}

/// One vector file's table as JSON, with its name under `file`.
fn file_json(name: &str, text: &str) -> Result<Json, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|e| format!("vectors-json: {name} is not TOML: {e}"))?;
    let mut json = serde_json::to_value(Value::Table(table))
        .map_err(|e| format!("vectors-json: {name}: {e}"))?;
    if let Json::Object(map) = &mut json {
        map.insert("file".to_owned(), Json::String(name.to_owned()));
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::file_json;

    #[test]
    fn a_file_keeps_its_values_and_gains_its_name() {
        let json = file_json("x.toml", "format = 1\n[[case]]\nname = \"a\"\n").unwrap();
        assert_eq!(json["file"], "x.toml");
        assert_eq!(json["format"], 1);
        assert_eq!(json["case"][0]["name"], "a");
    }

    #[test]
    fn a_file_that_isnt_toml_is_refused() {
        let refused = file_json("bad.toml", "format = ").err().unwrap_or_default();
        assert!(refused.contains("bad.toml is not TOML"));
    }
}
