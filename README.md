# Kouneli

Kouneli (κουνέλι, "rabbit") is a network layer that works the same over LoRa radio, local Wi-Fi, the internet and other links. Nodes are addressed by cryptographic keys, so identity and delivery don't depend on any one link or provider. It starts compatible with Reticulum's wire protocol, and its first user is the Ithrane ledger.

**Status:** not released. A node runs over TCP and UDP and interoperates with the reference Reticulum. Kotlin bindings for Android are built. Bluetooth LE between phones is built but not yet run on real phones, and the RNode driver keeps the radio off until a real device has been checked, so nothing goes over LoRa yet. Group delivery, and holding messages at the sender's node until their recipient appears, are in. Phase 2's gate and Phase 3's work are open: see `docs/phase-2-checklist.md` and `docs/phase-3-checklist.md`.

## Start here

- **Applications:** `docs/using-kouneli.md`, then `crates/kouneli-runner/examples/two_nodes.rs`. Before moving to a newer commit, read `docs/api-changelog.md`.
- **Running a node:** `docs/running-kounelid.md`.
- **Everyone else:** `spec/kouneli-spec.md` is the specification and is authoritative; `docs/adr/` records each decision and why.
- **Contributors and agents:** `AGENTS.md`, then `docs/testing.md`.

## Layout

```
spec/        specification, invariants, API conformance vectors (protected)
docs/        guides, decision records (adr/), the decision register, phase checklists
crates/      the Rust workspace: the protocol crates, the node runner, kounelid, bindings, simulator
android/     the Android library and the Kotlin vector runner
interop/     the rig that tests Kouneli against the reference Reticulum
xtask/       harness checks and project tooling
tools/       scripts the harness uses, such as the testing lock
.claude/     agent hooks and settings (protected)
```

## License

Not settled. The workspace declares Apache-2.0 OR MIT, spec §17's default, which is to be confirmed before the first public commit.
