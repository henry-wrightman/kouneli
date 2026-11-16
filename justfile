# Ami development commands. `just check` is the gate the Stop hook and CI run.

# Lint levels come only from the workspace config; flags from the environment
# could lower them (for example `--cap-lints warn`).
export RUSTFLAGS := ""
export CARGO_ENCODED_RUSTFLAGS := ""
export RUSTDOCFLAGS := "-D warnings"

# List the recipes.
default:
    @just --list

# Format, lints, harness checks, docs, fast tests and supply chain.
check: fmt-check lint xtask docs test deny

# Fail if any file isn't formatted.
fmt-check:
    cargo fmt --all --check

# Clippy with the workspace lints, warnings denied, every feature and target.
lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Harness checks; PR size is measured against origin/main when it exists.
xtask:
    cargo xtask check-all --base auto

# Build the API docs with warnings denied.
docs:
    cargo doc --workspace --no-deps --locked --quiet

# Fast tests.
test:
    cargo test --workspace --all-features --locked --quiet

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
    AMI_INTEROP_PYTHON="$python" cargo test -p amid --test interop --test interop_frames --locked -- --ignored

# Format the code.
fmt:
    cargo fmt --all
