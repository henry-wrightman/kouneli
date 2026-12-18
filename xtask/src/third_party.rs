//! check-arch's rules for third-party crates (D69): which Kouneli crates may
//! depend on a third-party crate directly, and with which features.
//! cargo-deny decides which crates are approved at all; these rules keep
//! each approved crate where the decisions put it.
//!
//! Dev-dependencies are exempt, since tests don't ship. The harness is exempt.

use crate::metadata::{Dep, DepKind, Metadata};
use crate::report::Report;

const CHECK: &str = "arch";
const HARNESS: &str = "xtask";

/// Who may depend on one third-party crate, by normal or build dependency.
struct Rule {
    krate: &'static str,
    /// Crates that may use it with any features.
    any: &'static [&'static str],
    /// Crates that may use it with these features only, and no default ones.
    limited: &'static [(&'static str, &'static [&'static str])],
    why: &'static str,
}

const fn crypto(krate: &'static str) -> Rule {
    Rule {
        krate,
        any: &["kouneli-crypto"],
        limited: &[],
        why: "crypto only through kouneli-crypto (D2)",
    }
}

/// The browser node's bindings, only in `kouneli-wasm` and its JavaScript
/// bindings, `kouneli-js` (ADR 0014, D81, D140).
const fn browser(krate: &'static str) -> Rule {
    Rule {
        krate,
        any: &["kouneli-wasm", "kouneli-js"],
        limited: &[],
        why: "browser bindings only in kouneli-wasm and kouneli-js (ADR 0014, D81, D140)",
    }
}

const RULES: [Rule; 17] = [
    Rule {
        krate: "tokio",
        any: &["kouneli-iface", "kouneli-runner", "kouneli-ws", "kounelid"],
        limited: &[("kouneli-core", &["sync"])],
        why: "the runtime stays at the edges (D1, ADR 0003)",
    },
    Rule {
        krate: "uniffi",
        any: &["kouneli-ffi"],
        limited: &[],
        why: "bindings only in kouneli-ffi (ADR 0006)",
    },
    Rule {
        krate: "nix",
        any: &["kouneli-iface"],
        limited: &[("kouneli-runner", &["fs"]), ("kounelid", &["signal"])],
        why: "serial ports in the RNode driver (D57); the keys file's lock in kouneli-runner (D10); \
              kounelid's stop signals (D111)",
    },
    crypto("aes"),
    crypto("cbc"),
    crypto("curve25519-dalek"),
    crypto("ed25519-dalek"),
    crypto("getrandom"),
    crypto("hkdf"),
    crypto("hmac"),
    crypto("sha1"),
    crypto("sha2"),
    crypto("x25519-dalek"),
    browser("js-sys"),
    browser("wasm-bindgen"),
    browser("wasm-bindgen-futures"),
    browser("web-sys"),
];

pub fn check(meta: &Metadata, report: &mut Report) {
    for pkg in meta.members.iter().filter(|p| p.name != HARNESS) {
        for dep in pkg.deps.iter().filter(|d| d.kind != DepKind::Dev) {
            if let Some(problem) = problem(&pkg.name, dep) {
                report.add(CHECK, format!("{} -> {}", pkg.name, dep.name), problem);
            }
        }
    }
}

fn problem(from: &str, dep: &Dep) -> Option<String> {
    let rule = RULES.iter().find(|r| r.krate == dep.name)?;
    if rule.any.contains(&from) {
        return None;
    }
    let Some((_, allowed)) = rule.limited.iter().find(|(name, _)| *name == from) else {
        return Some(format!(
            "{from} may not depend on {}: {}",
            dep.name, rule.why
        ));
    };
    let extra: Vec<&str> = dep
        .features
        .iter()
        .map(String::as_str)
        .filter(|f| !allowed.contains(f))
        .chain(dep.default_features.then_some("default"))
        .collect();
    (!extra.is_empty()).then(|| {
        format!(
            "{from} may use {} only with features: {}; found {}: {}",
            dep.name,
            allowed.join(", "),
            extra.join(", "),
            rule.why
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(name: &str, features: &[&str], default_features: bool) -> Dep {
        Dep {
            name: name.to_owned(),
            kind: DepKind::Normal,
            path: None,
            features: features.iter().map(|f| (*f).to_owned()).collect(),
            default_features,
        }
    }

    #[test]
    fn listed_crates_may_use_any_features() {
        assert_eq!(
            problem("kouneli-runner", &dep("tokio", &["rt", "net"], false)),
            None
        );
        assert_eq!(problem("kouneli-ffi", &dep("uniffi", &[], true)), None);
    }

    #[test]
    fn unlisted_crates_may_not_depend_at_all() {
        let found = problem("kouneli-ffi", &dep("tokio", &["sync"], false));
        assert!(found.is_some_and(|p| p.contains("kouneli-ffi may not depend on tokio")));
        let found = problem("kouneli-link", &dep("sha2", &[], false));
        assert!(found.is_some_and(|p| p.contains("crypto only through kouneli-crypto")));
    }

    #[test]
    fn limited_crates_keep_to_their_features() {
        assert_eq!(
            problem("kouneli-core", &dep("tokio", &["sync"], false)),
            None
        );
        let found = problem("kouneli-core", &dep("tokio", &["sync", "rt"], false));
        assert!(found.is_some_and(|p| p.contains("found rt")));
        let found = problem("kouneli-core", &dep("tokio", &["sync"], true));
        assert!(found.is_some_and(|p| p.contains("found default")));
    }

    #[test]
    fn other_crates_are_left_to_cargo_deny() {
        assert_eq!(problem("kouneli-types", &dep("bytes", &[], true)), None);
    }

    #[test]
    fn every_rule_names_a_distinct_crate() {
        let mut names: Vec<&str> = RULES.iter().map(|r| r.krate).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), RULES.len());
    }
}
