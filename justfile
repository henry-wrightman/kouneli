# Ami development commands. `just check` is the gate the Stop hook and CI run.

# Lint levels come only from the workspace config; flags from the environment
# could lower them (for example `--cap-lints warn`).
export RUSTFLAGS := ""
export CARGO_ENCODED_RUSTFLAGS := ""
export RUSTDOCFLAGS := "-D warnings"

# List the recipes.
default:
    @just --list

# Testing routine (docs/testing.md): `quick` while iterating and in the
# Stop hook, `feature` before a review, `check` and `gate` once per pull
# request. The heavy tiers take one lock shared with every Rust repository
# on the machine (tools/testing/heavy.sh), so suites queue, not overlap.

# While iterating and in the Stop hook: format, lints, harness checks, and
# the unit tests of the crates changed since origin/main.
quick: fmt-check lint xtask
    #!/usr/bin/env bash
    set -euo pipefail
    crates="$(tools/testing/changed-crates.sh | tr '\n' ' ')"
    if [ -z "${crates// /}" ]; then echo "quick: no crate changed"; exit 0; fi
    args=(); for c in $crates; do args+=(--package "$c"); done
    cargo test --lib --all-features --locked --quiet "${args[@]}"

# Before a review: `quick`, then every test of the changed crates, or of the
# ones named. A change to a crate others depend on runs only its own tests
# here; `check` runs everyone's. Heavy: takes the lock.
feature *crates: quick
    #!/usr/bin/env bash
    set -euo pipefail
    crates="{{ crates }}"
    [ -n "$crates" ] || crates="$(tools/testing/changed-crates.sh | tr '\n' ' ')"
    if [ -z "${crates// /}" ]; then echo "feature: no crate changed"; exit 0; fi
    args=(); for c in $crates; do args+=(--package "$c"); done
    echo "feature: testing $crates"
    tools/testing/heavy.sh cargo test --profile sim --all-features --locked --quiet "${args[@]}"

# Once per pull request, inside `gate`: format, lints, harness checks, docs,
# every test and supply chain. Heavy: takes the lock.
check:
    tools/testing/heavy.sh just _check

_check: fmt-check lint xtask docs test deny

# Once per pull request, after its reviews: `check`, then mutation testing
# of the protocol code changed since `base`. The interop suite runs too when
# the wire format or the daemon changed: `just interop`.
gate base="origin/main":
    just check
    tools/testing/heavy.sh just mutants {{ quote(base) }}

# Mutation testing of the protocol crates (spec §15, plus ami-node) changed
# since `base`, at two jobs at most. New files must be added to git first.
mutants base="origin/main":
    #!/usr/bin/env bash
    set -euo pipefail
    from="$(git merge-base {{ quote(base) }} HEAD)"
    mkdir -p target
    git diff "$from" > target/mutants.diff
    args=()
    for c in $(tools/testing/changed-crates.sh {{ quote(base) }}); do
        case "$c" in ami-wire|ami-route|ami-link|ami-node) args+=(--package "$c") ;; esac
    done
    if [ ${#args[@]} -eq 0 ]; then echo "mutants: no protocol crate changed"; exit 0; fi
    cargo mutants --in-diff target/mutants.diff --jobs 2 "${args[@]}"

# Fail if any file isn't formatted.
fmt-check:
    cargo fmt --all --check

# Clippy with the workspace lints, warnings denied, every feature and target.
lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Harness checks; PR size is measured against origin/main when it exists.
# Every invariant must name at least one test (Phase 1 item 14).
xtask:
    cargo xtask check-all --base auto --require-tests

# Build the API docs with warnings denied.
docs:
    cargo doc --workspace --no-deps --locked --quiet

# Every test, with the lightly optimized `sim` profile.
test:
    cargo test --workspace --all-features --profile sim --locked --quiet

# Licenses, approved crates and sources, against the committed lockfile.
# Works offline; advisories need the network, so they run in `deny-full`.
deny:
    cargo deny --locked --offline check bans licenses sources

# Every cargo-deny check, including advisories (fetches the advisory database). CI runs this.
deny-full:
    cargo deny --locked check

# Every fixture must be rejected by its check. Pass `--online` for the network ones.
fixtures *args:
    cargo xtask check-fixtures {{args}}

# Interop tests against the pinned reference Reticulum (ADR 0004, D49).
# Installs it by hash into target/interop/venv first. Pass the Python to use.
interop python="python3.12":
    #!/bin/sh
    set -eu
    python="$(sh interop/setup.sh {{python}})"
    AMI_INTEROP_PYTHON="$python" tools/testing/heavy.sh cargo test -p amid --test 'interop*' --locked -- --ignored

# Format the code.
fmt:
    cargo fmt --all
