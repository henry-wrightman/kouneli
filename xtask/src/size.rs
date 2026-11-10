//! check-size: file and function length limits (agent guide hard rule 8),
//! crate line budgets (spec §3), and PR size when a base is given.

use std::path::Path;

use syn::visit::{self, Visit};
use syn::{Block, ImplItemFn, ItemFn, Macro, Signature, TraitItemFn};

use crate::ctx::{self, Ctx};
use crate::macro_tokens;
use crate::pr_size;
use crate::report::Report;
use crate::spec_table;

const CHECK: &str = "size";
pub const MAX_FILE_LINES: usize = 400;
/// Physical lines from `fn` to the closing brace, comments and blank lines
/// included. Clippy's `too_many_lines` counts code lines only.
pub const MAX_FN_LINES: usize = 50;

pub fn check(ctx: &Ctx, report: &mut Report) -> Result<(), String> {
    let mut counted = Vec::new();
    for path in ctx::files_with_ext(ctx, "rs")? {
        let text = ctx::read(&path)?;
        let lines = text.lines().count();
        if lines > MAX_FILE_LINES {
            report.add(
                CHECK,
                ctx.rel(&path),
                format!("{lines} lines; files must stay within {MAX_FILE_LINES}"),
            );
        }
        check_functions(ctx, &path, &text, report)?;
        counted.push((ctx.rel(&path), lines));
    }
    check_budgets(ctx, &counted, report)?;
    pr_size::check(ctx, report)
}

fn check_functions(ctx: &Ctx, path: &Path, text: &str, report: &mut Report) -> Result<(), String> {
    let file =
        syn::parse_file(text).map_err(|e| format!("{}: cannot parse: {e}", ctx.rel(path)))?;
    let mut visitor = FnVisitor::default();
    visitor.visit_file(&file);
    for (name, start, end) in visitor.found {
        let lines = end.saturating_sub(start).saturating_add(1);
        if lines > MAX_FN_LINES {
            let message =
                format!("fn {name} spans {lines} lines; functions must stay within {MAX_FN_LINES}");
            report.add(CHECK, format!("{}:{start}", ctx.rel(path)), message);
        }
    }
    Ok(())
}

fn check_budgets(
    ctx: &Ctx,
    counted: &[(String, usize)],
    report: &mut Report,
) -> Result<(), String> {
    for rule in spec_table::load(ctx)? {
        let prefix = format!("crates/{}/", rule.name);
        let total = counted
            .iter()
            .filter(|(rel, _)| rel.starts_with(&prefix))
            .fold(0_usize, |sum, (_, lines)| sum.saturating_add(*lines));
        if total > rule.budget {
            let message = format!(
                "{total} lines of Rust, over its spec §3 budget of {}",
                rule.budget
            );
            report.add(CHECK, format!("crate {}", rule.name), message);
        }
    }
    Ok(())
}

/// Collects `(name, first line, last line)` for every function with a body,
/// including methods, trait default methods and nested functions.
#[derive(Default)]
struct FnVisitor {
    found: Vec<(String, usize, usize)>,
}

impl FnVisitor {
    fn record(&mut self, sig: &Signature, block: &Block) {
        let start = sig.fn_token.span.start().line;
        let end = block.brace_token.span.close().end().line;
        self.found.push((sig.ident.to_string(), start, end));
    }
}

impl<'ast> Visit<'ast> for FnVisitor {
    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        self.record(&item.sig, &item.block);
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        self.record(&item.sig, &item.block);
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast TraitItemFn) {
        if let Some(block) = &item.default {
            self.record(&item.sig, block);
        }
        visit::visit_trait_item_fn(self, item);
    }

    /// syn doesn't parse macro bodies, so scan their tokens for functions.
    fn visit_macro(&mut self, mac: &'ast Macro) {
        self.found
            .extend(macro_tokens::functions(mac.tokens.clone()));
        visit::visit_macro(self, mac);
    }
}

#[cfg(test)]
mod tests {
    use super::{FnVisitor, Visit};

    fn spans(src: &str) -> Vec<(String, usize, usize)> {
        let mut visitor = FnVisitor::default();
        visitor.visit_file(&syn::parse_file(src).unwrap());
        visitor.found
    }

    #[test]
    fn counts_physical_lines_including_comments() {
        let found = spans("fn a() {\n    // one\n\n    // two\n}\n");
        assert_eq!(found, [("a".to_owned(), 1, 5)]);
    }

    #[test]
    fn finds_methods_trait_defaults_and_nested_functions() {
        let src = "impl S { fn m(&self) {} }\ntrait T { fn d() {} fn r(); }\nfn outer() { fn inner() {} }";
        let names: Vec<String> = spans(src).into_iter().map(|(n, _, _)| n).collect();
        assert_eq!(names, ["m", "d", "outer", "inner"]);
    }
}
