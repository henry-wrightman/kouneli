//! check-docs: every crate has crate-level documentation, and relative links
//! in Markdown files point at files that exist. `just check` also builds the
//! rustdoc with warnings denied.

use std::path::Path;

use syn::AttrStyle;

use crate::ctx::{self, Ctx};
use crate::metadata;
use crate::report::Report;

const CHECK: &str = "docs";

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    for pkg in metadata::load(ctx, false)?.members {
        check_crate_docs(ctx, &pkg.dir, &pkg.name, report)?;
    }
    for path in ctx::files_with_ext(ctx, "md")? {
        check_links(ctx, &path, report)?;
    }
    Ok(())
}

fn check_crate_docs(ctx: &Ctx, dir: &Path, name: &str, report: &mut Report) -> Result<(), String> {
    let lib = dir.join("src/lib.rs");
    let root = if lib.is_file() {
        lib
    } else {
        dir.join("src/main.rs")
    };
    let file = syn::parse_file(&ctx::read(&root)?)
        .map_err(|e| format!("{}: cannot parse: {e}", ctx.rel(&root)))?;
    let documented = file.attrs.iter().any(|a| {
        matches!(a.style, AttrStyle::Inner(_)) && doc_text(a).is_some_and(|t| !t.trim().is_empty())
    });
    if !documented {
        report.add(
            CHECK,
            ctx.rel(&root),
            format!("crate {name} has no `//!` crate documentation"),
        );
    }
    Ok(())
}

/// The text of a `#[doc = "..."]` attribute.
fn doc_text(attr: &syn::Attribute) -> Option<String> {
    let syn::Meta::NameValue(pair) = &attr.meta else {
        return None;
    };
    if !pair.path.is_ident("doc") {
        return None;
    }
    match &pair.value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(text),
            ..
        }) => Some(text.value()),
        _ => None,
    }
}

fn check_links(ctx: &Ctx, path: &Path, report: &mut Report) -> Result<(), String> {
    let text = ctx::read(path)?;
    let dir = path.parent().unwrap_or(&ctx.root);
    let mut in_code_block = false;
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_code_block = !in_code_block;
            continue;
        }
        if in_code_block {
            continue;
        }
        for target in link_targets(line)
            .into_iter()
            .filter(|t| !target_exists(dir, t))
        {
            let location = format!("{}:{}", ctx.rel(path), index.saturating_add(1));
            report.add(CHECK, location, format!("broken link `{target}`"));
        }
    }
    Ok(())
}

/// Local link targets in `[text](target)` links, without anchors or titles.
pub fn link_targets(line: &str) -> Vec<String> {
    line.match_indices("](")
        .filter_map(|(start, _)| local_target(line.get(start.saturating_add(2)..)?))
        .collect()
}

fn local_target(rest: &str) -> Option<String> {
    let raw = match rest.strip_prefix('<') {
        Some(bracketed) => bracketed.get(..bracketed.find('>')?)?,
        None => rest.get(..rest.find(')')?)?.split_whitespace().next()?,
    };
    let external = raw.starts_with('#') || raw.contains("://") || raw.starts_with("mailto:");
    let path = raw.split('#').next()?;
    (!external && !path.is_empty()).then(|| path.to_owned())
}

fn target_exists(dir: &Path, target: &str) -> bool {
    let decoded = target.replace("%20", " ");
    if dir.join(&decoded).exists() {
        return true;
    }
    // Allow a `:line` suffix, as in `src/lib.rs:42`.
    decoded.rsplit_once(':').is_some_and(|(path, line)| {
        line.chars().all(|c| c.is_ascii_digit()) && dir.join(path).exists()
    })
}

#[cfg(test)]
mod tests {
    use super::link_targets;

    #[test]
    fn keeps_local_targets_and_drops_external_anchors_and_titles() {
        let line = "See [a](docs/a.md#part), [b](https://x.y), [c](#top), [d](<my file.md>), [e](e.md \"t\").";
        assert_eq!(link_targets(line), ["docs/a.md", "my file.md", "e.md"]);
    }
}
