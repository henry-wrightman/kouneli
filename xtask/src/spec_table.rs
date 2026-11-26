//! Reads the crate table in spec §3: crate names, allowed Kouneli dependencies
//! and line budgets. The spec is authoritative, so the checks read it rather
//! than keeping a copy.

use crate::ctx::{self, Ctx};

pub struct CrateRule {
    pub name: String,
    /// Kouneli crates this crate may depend on.
    pub allowed: Vec<String>,
    /// Maximum lines of Rust in the crate.
    pub budget: usize,
}

struct Row {
    name: String,
    deps: String,
    budget: usize,
}

pub fn load(ctx: &Ctx) -> Result<Vec<CrateRule>, String> {
    parse(&ctx::read(&ctx.path("spec/kouneli-spec.md"))?)
}

pub fn parse(spec: &str) -> Result<Vec<CrateRule>, String> {
    let rows = spec
        .lines()
        .filter_map(row)
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Err("spec §3 crate table not found".to_owned());
    }
    let names: Vec<String> = rows.iter().map(|r| r.name.clone()).collect();
    let mut rules = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let allowed = allowed_deps(&row.deps, &names, index)?;
        rules.push(CrateRule {
            name: row.name.clone(),
            allowed,
            budget: row.budget,
        });
    }
    Ok(rules)
}

/// A table row whose first cell is a backticked Kouneli crate name.
fn row(line: &str) -> Option<Result<Row, String>> {
    let cells: Vec<&str> = line.split('|').map(str::trim).collect();
    let name = cells.get(1)?.strip_prefix('`')?.strip_suffix('`')?;
    if !(name.starts_with("kouneli-") || name == "kounelid") {
        return None;
    }
    Some(row_from_cells(name, &cells))
}

fn row_from_cells(name: &str, cells: &[&str]) -> Result<Row, String> {
    let deps = cells
        .get(3)
        .ok_or_else(|| format!("§3 row `{name}` has no dependency column"))?;
    let budget = cells
        .get(4)
        .ok_or_else(|| format!("§3 row `{name}` has no line budget"))?;
    let parsed = budget
        .replace(',', "")
        .parse::<usize>()
        .map_err(|e| format!("§3 row `{name}`: bad line budget `{budget}`: {e}"))?;
    Ok(Row {
        name: name.to_owned(),
        deps: (*deps).to_owned(),
        budget: parsed,
    })
}

fn allowed_deps(deps: &str, names: &[String], index: usize) -> Result<Vec<String>, String> {
    let own = names.get(index);
    match deps {
        "none" => Ok(Vec::new()),
        "all of the above" => Ok(names.iter().take(index).cloned().collect()),
        "all" => Ok(names.iter().filter(|n| Some(*n) != own).cloned().collect()),
        list => list
            .split(',')
            .map(|short| full_name(short.trim(), names))
            .collect(),
    }
}

fn full_name(short: &str, names: &[String]) -> Result<String, String> {
    let prefixed = format!("kouneli-{short}");
    names
        .iter()
        .find(|n| **n == prefixed || *n == short)
        .cloned()
        .ok_or_else(|| format!("spec §3 names an unknown crate `{short}`"))
}

#[cfg(test)]
mod tests {
    use super::parse;

    const TABLE: &str = "\
| Crate | Responsibility | May depend on | Line budget |
| --- | --- | --- | --- |
| `kouneli-types` | Ids, limits | none | 1,500 |
| `kouneli-wire` | Packets | types | 2,500 |
| `kouneli-core` | API, wiring | all of the above | 1,500 |
| `kouneli-sim` | Simulator | all | 3,000 |
| `kounelid` | Daemon | core | 1,000 |
";

    #[test]
    fn reads_names_dependencies_and_budgets() {
        let rules = parse(TABLE).unwrap();
        let names: Vec<_> = rules.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "kouneli-types",
                "kouneli-wire",
                "kouneli-core",
                "kouneli-sim",
                "kounelid"
            ]
        );
        assert!(rules[0].allowed.is_empty());
        assert_eq!(rules[1].allowed, ["kouneli-types"]);
        assert_eq!(rules[2].allowed, ["kouneli-types", "kouneli-wire"]);
        assert_eq!(
            rules[3].allowed,
            ["kouneli-types", "kouneli-wire", "kouneli-core", "kounelid"]
        );
        assert_eq!(rules[4].allowed, ["kouneli-core"]);
        assert_eq!(rules[1].budget, 2_500);
    }

    #[test]
    fn rejects_unknown_dependency_names() {
        let bad = "| `kouneli-wire` | Packets | nonsense | 2,500 |";
        assert!(parse(bad).is_err());
    }

    #[test]
    fn rejects_a_spec_without_the_table() {
        assert!(parse("# Spec\nno table here").is_err());
    }
}
