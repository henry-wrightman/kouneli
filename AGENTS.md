# Kouneli agent guide

Kouneli (κουνέλι, "rabbit") is a network layer that works the same over LoRa, Wi-Fi, the internet and other links. Ithrane, a ledger in a separate repository, depends on Kouneli's public API.

## Read first, in order

1. `spec/kouneli-spec.md`: the specification. It is authoritative.
2. `spec/invariants.toml`: properties that tests must enforce.
3. `docs/adr/`: decisions already made, and why.
4. `docs/phase-3-checklist.md`: the current work. `docs/phase-2-checklist.md` still has open items, which wait for hardware.

If the spec and the code disagree, the spec wins. If the spec is wrong or unclear, stop and propose a spec change. Never work around it in code.

## Hard rules

1. Do not edit protected paths. `xtask/protected-paths.txt` lists them all: the spec, this guide and agent settings, the harness and CI, the lint, toolchain and dependency rules, the root `Cargo.toml`, and the Android build's dependency files. Read the list before your first edit. In Claude Code, hooks block most such edits; with any other tool, nothing stops you but this rule. Propose the change in your reply instead.
2. Never weaken or delete a test, invariant, lint, limit or fixture to make a check pass.
3. No `unsafe`, no `unwrap`/`expect`/`panic!` on input paths, no indexing that can panic, no unbounded queues or collections on network paths.
4. No new dependency without human approval. Crypto only through `kouneli-crypto`, which wraps reviewed libraries.
5. Do not copy code or documentation text from the reference Reticulum implementation. Its license is not standard open source.
6. Never commit secrets, keys or `.env` files. Never commit to `main` directly; work on a branch.
7. Do not push, publish crates, deploy, or transmit on real radios unless the human asked for that specific action.
8. Keep files under 400 lines and functions under 50 lines. Split by responsibility, not by line count alone.
9. The public API in spec §12 is shared with Ithrane. Changing it is a protected change.

## Workflow for each change

1. Pick one task from the checklist or an issue. One concern per change.
2. Write the failing test or invariant first. For a bug, the test must fail on the current code.
3. Make the smallest change that passes. Add an abstraction only when a second real use exists.
4. While iterating, run the tests you're changing and `just quick` (format, lints, architecture and size checks, the changed crates' unit tests). Before you call a change finished, run `just done`, which skips what already passed; Claude Code's Stop hook runs it for you. If it fails and you can't fix it, say so. Before a review, `just feature`. Once per pull request, after its reviews, `just gate`. See `docs/testing.md`.
5. Ask for a fresh review: a separate reviewer gets the diff and the spec, not your reasoning.
6. Open a PR using the template: requirement, threat considered, tests added, what isn't verified.

## Autonomy

| Paths | Who can merge |
| --- | --- |
| Docs, tests that only add coverage, `kouneli-sim` | Agent, after CI passes |
| `kouneli-iface`, `kouneli-ffi`, `kouneli-wasm`, `kouneli-js`, `kouneli-vectors`, `kouneli-runner`, `kounelid` | Human, after CI and agent review |
| `kouneli-types`, `kouneli-crypto`, `kouneli-wire`, `kouneli-radio`, `kouneli-route`, `kouneli-link`, `kouneli-transfer`, `kouneli-delivery`, `kouneli-mode`, `kouneli-node`, `kouneli-core`, `kouneli-ws` | Human, after an adversarial review |
| Protected paths | Human only |
| Any pull request from outside the project, whatever it changes | Human only |

## Harness lock

During Phase 0 agents build the harness itself (`xtask/`, CI, lint configs). When the Phase 0 gate passes, the human creates `.harness-locked`, and from then on those paths are protected too. Agents must never create, edit or delete `.harness-locked`.

## Definition of done

- Spec requirement named, tests written first, all checks green.
- No new warnings, no lint exceptions without a written reason.
- Fuzz target added for any new parser.
- Docs updated only where behavior changed. No status reports or summaries committed to the repo.
- Anything not verified is stated in the PR.
