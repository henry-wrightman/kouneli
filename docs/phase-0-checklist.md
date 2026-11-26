# Phase 0 checklist

Goal: a repository where a deliberately bad change of each kind is rejected automatically, before any protocol code is written. Work through these in order. The human creates `.harness-locked` when the gate passes.

1. [ ] **Repository settings** (human): default-branch protection, required checks, no direct pushes, signed commits, `CODEOWNERS` covering protected paths.
2. [x] **Toolchain:** `rust-toolchain.toml`, committed `Cargo.lock`, GitHub Actions pinned by commit hash.
3. [x] **Workspace:** empty crates from spec §3 with their allowed dependencies.
4. [x] **Supply chain:** `cargo-deny` for licenses, bans and advisories; new dependencies need human approval.
5. [x] **Lints:** `[workspace.lints]` with `unsafe_code = "forbid"` and Clippy denies for `unwrap_used`, `expect_used`, `panic`, `indexing_slicing`, `arithmetic_side_effects`, `as_conversions`, `todo`, `dbg_macro`, `allow_attributes_without_reason`; `clippy.toml` with `too-many-lines-threshold = 50` and banned unbounded channels.
6. [x] **`xtask` checks:** `check-arch` (dependency table), `check-size` (400-line files, crate budgets, PR size), `check-trace` (every invariant names a test), `check-docs`, `check-release-deps` (no test-only crates in release builds).
7. [x] **`justfile`:** `just check` runs format, lints, `xtask` checks and fast tests in about 2 minutes.
8. [x] **Fixtures:** `xtask/fixtures/` holds one bad example per rule, and CI fails if any fixture passes its check.
9. [ ] **CI:** PR tier (all tests, changed-file mutation testing, short fuzz, golden vectors, secret scan) and nightly tier (full mutation, long fuzz, long simulation).
10. [ ] **Heartbeat:** scheduled jobs report to an outside monitor so a silently disabled job is noticed.
11. [x] **Reticulum-rs check:** confirm it supports announces, links and RNode LoRa interfaces at a pinned version; record the result as ADR 0002.
12. [x] **Simulator skeleton:** `kouneli-sim` with a seeded clock and link models for loss, delay and LoRa airtime.
13. [x] **API conformance vectors:** first vectors for spec §12 in `spec/vectors/` (proposed by an agent, approved by the human).

**Gate:** every rule's fixture is rejected, `just check` and CI pass on the empty workspace, and the Reticulum-rs decision is recorded.
