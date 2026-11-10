//! check-trace: every invariant in `spec/invariants.toml` is well formed and
//! names tests that exist. With `--require-tests`, every invariant must name
//! at least one test.

use std::collections::BTreeSet;

use toml::Value;

use crate::ctx::{self, Ctx};
use crate::report::Report;

const CHECK: &str = "trace";
const FILE: &str = "spec/invariants.toml";

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    let table = ctx::read_toml(&ctx.path(FILE))?;
    let invariants = table
        .get("invariant")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{FILE} has no [[invariant]] entries"))?;
    let mut seen = BTreeSet::new();
    for invariant in invariants {
        check_invariant(ctx, invariant, &mut seen, report)?;
    }
    Ok(())
}

fn check_invariant(
    ctx: &Ctx,
    inv: &Value,
    seen: &mut BTreeSet<String>,
    report: &mut Report,
) -> Result<(), String> {
    let id = inv
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if id.is_empty() {
        report.add(CHECK, FILE, "invariant without an `id`");
        return Ok(());
    }
    let location = format!("invariant {id}");
    if !seen.insert(id.clone()) {
        report.add(
            CHECK,
            location.clone(),
            format!("duplicate invariant id {id}"),
        );
    }
    if inv
        .get("text")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        report.add(CHECK, location.clone(), "has no `text`");
    }
    let Some(tests) = inv.get("tests").and_then(Value::as_array) else {
        report.add(CHECK, location, "`tests` must be a list");
        return Ok(());
    };
    if tests.is_empty() && ctx.require_tests {
        report.add(CHECK, location.clone(), "names no tests");
    }
    for test in tests {
        match test.as_str() {
            Some(name) => check_test(ctx, &location, name, report)?,
            None => report.add(CHECK, location.clone(), "test names must be strings"),
        }
    }
    Ok(())
}

/// A test is named `<crate>::<module path>::<test fn>`; the crate must exist
/// and define a function with that name.
fn check_test(ctx: &Ctx, location: &str, name: &str, report: &mut Report) -> Result<(), String> {
    let krate = name.split("::").next().unwrap_or_default();
    let func = name.rsplit("::").next().unwrap_or_default();
    let dir = if krate == "xtask" {
        ctx.path("xtask")
    } else {
        ctx.path(&format!("crates/{krate}"))
    };
    if krate.is_empty() || func.is_empty() || krate == func || !dir.is_dir() {
        let message =
            format!("test `{name}` must be `<crate>::<path>::<test fn>` for a workspace crate");
        report.add(CHECK, location, message);
        return Ok(());
    }
    for file in ctx::files_with_ext_in(ctx, &dir, "rs")? {
        if defines_fn(&ctx::read(&file)?, func) {
            return Ok(());
        }
    }
    report.add(
        CHECK,
        location,
        format!(
            "test `{name}` not found: no `fn {func}` in {}",
            ctx.rel(&dir)
        ),
    );
    Ok(())
}

/// Whether `text` contains `fn <name>` followed by a non-identifier character.
pub fn defines_fn(text: &str, name: &str) -> bool {
    let needle = format!("fn {name}");
    text.match_indices(&needle).any(|(start, _)| {
        let next = text
            .get(start.saturating_add(needle.len())..)
            .and_then(|rest| rest.chars().next());
        !next.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::defines_fn;

    #[test]
    fn matches_whole_function_names_only() {
        let text = "#[test]\nfn parses_header() {}\nfn parses_header_twice() {}";
        assert!(defines_fn(text, "parses_header"));
        assert!(defines_fn(text, "parses_header_twice"));
        assert!(!defines_fn(text, "parses"));
        assert!(!defines_fn(text, "missing"));
    }
}
