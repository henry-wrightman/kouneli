//! check-lints, source half: lint exceptions in Rust code.
//!
//! Clippy already requires a `reason` on `#[expect]`. This adds what Clippy
//! can't: no crate- or module-wide exceptions, no exceptions for whole lint
//! groups, reasons that say something, no `warn` attributes lowering levels,
//! and no `#[path]` or `include!` pulling in source the checks can't see.
//! Raw identifiers (`r#allow`) and attributes inside macros are covered too.

use syn::ext::IdentExt;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{AttrStyle, Attribute, Expr, Lit, Macro, Meta, MetaList, Token};

use crate::ctx::{self, Ctx};
use crate::macro_tokens::{self, MacroAttr};
use crate::report::Report;

const CHECK: &str = "lints";

/// Shortest reason accepted; a reason should say why, not just exist.
const MIN_REASON_CHARS: usize = 10;

const LINT_GROUPS: [&str; 20] = [
    "warnings",
    "unused",
    "nonstandard_style",
    "future_incompatible",
    "let_underscore",
    "rust_2018_idioms",
    "rust_2018_compatibility",
    "rust_2021_compatibility",
    "rust_2024_compatibility",
    "refining_impl_trait",
    "clippy::all",
    "clippy::correctness",
    "clippy::suspicious",
    "clippy::style",
    "clippy::complexity",
    "clippy::perf",
    "clippy::pedantic",
    "clippy::restriction",
    "clippy::nursery",
    "clippy::cargo",
];

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    for path in ctx::files_with_ext(ctx, "rs")? {
        let location = ctx.rel(&path);
        let file = syn::parse_file(&ctx::read(&path)?)
            .map_err(|e| format!("{location}: cannot parse: {e}"))?;
        let mut visitor = AttrVisitor::default();
        visitor.visit_file(&file);
        for (line, problem) in visitor.problems {
            report.add(CHECK, format!("{location}:{line}"), problem);
        }
    }
    Ok(())
}

#[derive(Default)]
struct AttrVisitor {
    problems: Vec<(usize, String)>,
}

impl AttrVisitor {
    fn add(&mut self, line: usize, found: Vec<String>) {
        self.problems
            .extend(found.into_iter().map(|problem| (line, problem)));
    }
}

impl<'ast> Visit<'ast> for AttrVisitor {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        let line = attr.pound_token.span.start().line;
        let inner = matches!(attr.style, AttrStyle::Inner(_));
        self.add(line, problems(&attr.meta, inner));
        visit::visit_attribute(self, attr);
    }

    /// syn doesn't parse macro bodies, so scan their tokens.
    fn visit_macro(&mut self, mac: &'ast Macro) {
        let line = mac.path.span().start().line;
        if path_name(&mac.path) == "include" {
            self.add(
                line,
                vec!["`include!` pulls in source the checks can't see".to_owned()],
            );
        }
        for attr in macro_tokens::attributes(mac.tokens.clone()) {
            match attr {
                MacroAttr::Parsed { line, inner, meta } => self.add(line, problems(&meta, inner)),
                MacroAttr::FromVariable { line } => self.add(line, vec![VARIABLE_ATTR.to_owned()]),
            }
        }
        visit::visit_macro(self, mac);
    }
}

const VARIABLE_ATTR: &str = "attribute built from a macro variable can't be checked; write it out";

/// Problems with one attribute. `inner` is true for `#![...]`.
pub fn problems(meta: &Meta, inner: bool) -> Vec<String> {
    let Some(name) = meta
        .path()
        .get_ident()
        .map(|ident| ident.unraw().to_string())
    else {
        return Vec::new();
    };
    match (name.as_str(), meta) {
        ("path", _) => vec!["`#[path]` loads a module from a file the checks can't see".to_owned()],
        ("warn", _) => {
            vec!["`warn` lowers a lint level; the workspace lint levels are fixed".to_owned()]
        }
        ("cfg_attr", Meta::List(list)) => cfg_attr_problems(list, inner),
        ("allow" | "expect", Meta::List(list)) => exception_problems(list, &name, inner),
        ("allow" | "expect", _) => vec![format!("malformed `{name}` attribute")],
        _ => Vec::new(),
    }
}

fn nested(list: &MetaList) -> syn::Result<Punctuated<Meta, Token![,]>> {
    list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
}

/// `cfg_attr(condition, attr, ...)`: check each attribute after the condition.
fn cfg_attr_problems(list: &MetaList, inner: bool) -> Vec<String> {
    match nested(list) {
        Ok(items) => items
            .iter()
            .skip(1)
            .flat_map(|meta| problems(meta, inner))
            .collect(),
        Err(_) => vec!["cannot parse `cfg_attr`".to_owned()],
    }
}

fn exception_problems(list: &MetaList, kind: &str, inner: bool) -> Vec<String> {
    let mut found = Vec::new();
    if inner {
        found.push(format!(
            "crate- or module-level `#![{kind}]` is not allowed; put `#[expect]` on the item"
        ));
    }
    let Ok(items) = nested(list) else {
        found.push(format!("cannot parse `{kind}`"));
        return found;
    };
    let mut reason = None;
    for item in &items {
        match item {
            Meta::Path(path) => {
                let lint = path_name(path);
                if LINT_GROUPS.contains(&lint.as_str()) {
                    found.push(format!(
                        "`{kind}({lint})` covers a whole lint group; name the single lint"
                    ));
                }
            }
            Meta::NameValue(pair) if pair.path.is_ident("reason") => {
                reason = Some(string_literal(&pair.value))
            }
            _ => {}
        }
    }
    found.extend(reason_problem(kind, reason));
    found
}

fn reason_problem(kind: &str, reason: Option<Option<String>>) -> Option<String> {
    match reason {
        None => Some(format!("`{kind}` without a `reason`")),
        Some(None) => Some(format!("`{kind}` reason must be a string literal")),
        Some(Some(text)) if text.trim().chars().count() < MIN_REASON_CHARS => Some(format!(
            "`{kind}` reason is empty or too short; say why in at least {MIN_REASON_CHARS} characters"
        )),
        Some(Some(_)) => None,
    }
}

fn string_literal(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Str(text) => Some(text.value()),
            _ => None,
        },
        _ => None,
    }
}

fn path_name(path: &syn::Path) -> String {
    path.segments
        .iter()
        .map(|s| s.ident.unraw().to_string())
        .collect::<Vec<_>>()
        .join("::")
}

#[cfg(test)]
mod tests {
    use super::problems;

    fn check(src: &str) -> Vec<String> {
        let file = syn::parse_file(src).unwrap();
        let mut found = Vec::new();
        for attr in &file.attrs {
            found.extend(problems(&attr.meta, true));
        }
        for item in &file.items {
            if let syn::Item::Fn(f) = item {
                for attr in &f.attrs {
                    found.extend(problems(&attr.meta, false));
                }
            }
        }
        found
    }

    #[test]
    fn accepts_an_item_expect_with_a_real_reason() {
        let src = "#[expect(clippy::unwrap_used, reason = \"checked two lines above\")] fn f() {}";
        assert!(check(src).is_empty());
    }

    #[test]
    fn rejects_empty_short_and_missing_reasons() {
        assert_eq!(
            check("#[expect(clippy::panic, reason = \"\")] fn f() {}").len(),
            1
        );
        assert_eq!(
            check("#[expect(clippy::panic, reason = \"x\")] fn f() {}").len(),
            1
        );
        assert_eq!(check("#[expect(clippy::panic)] fn f() {}").len(), 1);
    }

    #[test]
    fn rejects_crate_level_groups_warn_and_cfg_attr() {
        assert!(!check("#![expect(clippy::panic, reason = \"long enough reason\")]").is_empty());
        assert!(
            !check("#[expect(clippy::restriction, reason = \"long enough\")] fn f() {}").is_empty()
        );
        assert!(!check("#[warn(clippy::panic)] fn f() {}").is_empty());
        assert!(!check("#[cfg_attr(test, allow(clippy::restriction))] fn f() {}").is_empty());
    }

    #[test]
    fn ignores_unrelated_attributes() {
        assert!(check("#[inline] #[deny(clippy::panic)] #[doc = \"x\"] fn f() {}").is_empty());
    }
}
