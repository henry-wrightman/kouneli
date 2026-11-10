# Ami

Ami (網, "net") is a network layer that works the same over LoRa radio, local Wi-Fi, the internet and other links. Nodes are addressed by cryptographic keys, so identity and delivery don't depend on any one link or provider. It starts compatible with Reticulum's wire protocol, and its first user is the Kizuna ledger.

**Status:** Phase 0, specification and harness. No protocol code yet.

## Layout

```
spec/        specification, invariants, conformance vectors (protected)
docs/adr/    decision records
docs/        phase checklists and research background
crates/      Rust workspace (created in Phase 0)
xtask/       harness checks and project tooling
.claude/     agent hooks and settings (protected)
```

## Start here

- Humans: read `spec/ami-spec.md`, then `docs/phase-0-checklist.md`.
- Agents: read `AGENTS.md` first.

## License

To be decided before the first public commit (default proposal: Apache-2.0 OR MIT).
