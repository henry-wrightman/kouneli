//! syn doesn't parse inside macro invocations or `macro_rules!` bodies, so
//! these helpers scan their raw tokens for lint attributes and function bodies.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::Meta;

pub enum MacroAttr {
    /// A `#[...]` or `#![...]` attribute that parses as a normal attribute.
    Parsed {
        line: usize,
        inner: bool,
        meta: Box<Meta>,
    },
    /// An attribute starting with a macro variable, such as `#[$kind(...)]`,
    /// which can't be checked until the macro is expanded.
    FromVariable { line: usize },
}

/// Every attribute in `tokens`, at any depth.
pub fn attributes(tokens: TokenStream) -> Vec<MacroAttr> {
    let mut found = Vec::new();
    collect_attributes(tokens, &mut found);
    found
}

fn collect_attributes(tokens: TokenStream, found: &mut Vec<MacroAttr>) {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    for (index, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Group(group) => collect_attributes(group.stream(), found),
            TokenTree::Punct(p) if p.as_char() == '#' => found.extend(attribute_at(&trees, index)),
            _ => {}
        }
    }
}

fn attribute_at(trees: &[TokenTree], hash: usize) -> Option<MacroAttr> {
    let line = trees.get(hash)?.span().start().line;
    let next = hash.checked_add(1)?;
    let (inner, group_index) = match trees.get(next)? {
        TokenTree::Punct(p) if p.as_char() == '!' => (true, next.checked_add(1)?),
        _ => (false, next),
    };
    let TokenTree::Group(group) = trees.get(group_index)? else {
        return None;
    };
    if group.delimiter() != Delimiter::Bracket {
        return None;
    }
    let first = group.stream().into_iter().next();
    if matches!(&first, Some(TokenTree::Punct(p)) if p.as_char() == '$') {
        return Some(MacroAttr::FromVariable { line });
    }
    let meta = Box::new(syn::parse2::<Meta>(group.stream()).ok()?);
    Some(MacroAttr::Parsed { line, inner, meta })
}

/// `(name, first line, last line)` of every `fn name(...) { ... }` in `tokens`.
pub fn functions(tokens: TokenStream) -> Vec<(String, usize, usize)> {
    let mut found = Vec::new();
    collect_functions(tokens, &mut found);
    found
}

fn collect_functions(tokens: TokenStream, found: &mut Vec<(String, usize, usize)>) {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    for (index, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Group(group) => collect_functions(group.stream(), found),
            TokenTree::Ident(ident) if ident == "fn" => found.extend(function_at(&trees, index)),
            _ => {}
        }
    }
}

/// The function starting at the `fn` token: its body is the first brace group
/// after it, unless a `;` ends a bodiless declaration first.
fn function_at(trees: &[TokenTree], fn_index: usize) -> Option<(String, usize, usize)> {
    let start = trees.get(fn_index)?.span().start().line;
    let after = fn_index.checked_add(1)?;
    let name = match trees.get(after)? {
        TokenTree::Ident(ident) => ident.to_string(),
        _ => "<generated>".to_owned(),
    };
    for tree in trees.iter().skip(after) {
        match tree {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => {
                return Some((name, start, group.span_close().end().line));
            }
            TokenTree::Punct(p) if p.as_char() == ';' => return None,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{MacroAttr, attributes, functions};

    fn tokens(src: &str) -> proc_macro2::TokenStream {
        src.parse().unwrap()
    }

    #[test]
    fn finds_attributes_at_any_depth() {
        let found = attributes(tokens(
            "mod m { #![expect(x, reason = \"y\")] #[$kind(z)] fn f() {} }",
        ));
        assert!(matches!(found[0], MacroAttr::Parsed { inner: true, .. }));
        assert!(matches!(found[1], MacroAttr::FromVariable { .. }));
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn finds_function_bodies_and_skips_declarations() {
        let found = functions(tokens("fn a() {\n}\ntrait T { fn b(); }\nfn $name() {}"));
        assert_eq!(
            found,
            [("a".to_owned(), 1, 2), ("<generated>".to_owned(), 4, 4)]
        );
    }
}
