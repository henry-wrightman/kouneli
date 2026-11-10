# Phase 1 checklist

Goal (spec §16): Ami's own Reticulum-compatible backend behind the public API in spec §12, over TCP, UDP and LoRa through RNode, with a Linux daemon.

**Gate:** the interop suite passes against the pinned reference Reticulum (COMPAT-1), real-radio measurements are published (spec §15), and every invariant names a passing test (`--require-tests` on).

## Before protocol code (human)

1. [ ] **Harness lock:** create `.harness-locked`. Phase 0 items 1 (branch protection) and 10 (heartbeat) can follow.
2. [ ] **License review** of the reference implementation (spec §4, §17: before Phase 1).
3. [ ] **Dependency approvals** in `deny.toml`, each pinned to a major version with a reason:
   - Crypto (§9), only inside `ami-crypto`: X25519, Ed25519, AES-256-CBC, HMAC-SHA256, HKDF, SHA-256, a CSPRNG, zeroizing secrets and constant-time comparison.
   - `bytes`, for the §12 API.
   - An async runtime for `amid` and the interfaces.
   - Serial port access for RNode. `serialport` already has an MPL exception.
   - A TOML reader as a dev-dependency for the vector runner.

## Work (agent unless marked; one concern per PR)

4. [ ] **Reference pin (ADR 0003).** Choose the Python Reticulum release that interop runs against. From its behaviour and public descriptions only (§4), record the facts the spec marks *verify*:
   - identity and destination hash sizes (§5)
   - header layout and the 500-byte packet limit (§6)
   - the token format (§9)
5. [ ] **Interop rig.** Run the pinned reference daemon as a separate program, never a Cargo dependency, so tests can exchange packets with it. Add a nightly CI job for it. COMPAT-1.
6. [ ] **`ami-types`.** Identity hashes, destinations, aspects, priority classes and limits. Also the §12 public types: `SendError`, receipts, `LinkQuality` and `Inbound` with the §12 drop and order rules. Kizuna then swaps out its placeholder copy.
7. [ ] **`ami-crypto`.** Thin wrappers over the approved libraries:
   - secrets are zeroized and never logged
   - MAC comparison runs in constant time
   - known-answer tests use values produced by the reference
   - CRYPTO-1 helpers
8. [ ] **`ami-wire`.**
   - Strict packet parsing and encoding (§6): reject oversize input before allocating, and reject unknown flags and trailing bytes.
   - Announce encoding and verification: destination binding, then signature.
   - Packet hashes.
   - A fuzz target and a round-trip property test for every parser. WIRE-1, WIRE-2, WIRE-3, the wire half of ROUTE-1.
9. [ ] **`ami-route`.**
   - Announce handling.
   - Path tables with the 128-hop limit and expiry.
   - A capped share of bandwidth for announces.
   - Bounded tables with eviction by age and priority.
   - Sender scores (§8).

   RES-1, ROUTE-1.
10. [ ] **`ami-link`.**
    - The three-packet link handshake with forward secrecy.
    - Encrypted single-packet delivery.
    - Links with acknowledgements.
    - Signed delivery receipts.
    - Chunked transfer (§9, §10).
11. [ ] **`ami-iface`.**
    - TCP, UDP broadcast, and RNode over USB serial.
    - The largest payload per interface.
    - Region radio limits (§7, RADIO-1).
    - No encrypted traffic on amateur-band interfaces (CRYPTO-1).
12. [ ] **`ami-core`.**
    - The internal backend trait.
    - The Reticulum-compatible backend, and `ami-sim` as a second backend.
    - The §12 `Network` implementation.
    - A runner for `spec/vectors/` against both backends: API-1, API-2, RES-1, PRIO-1. This closes Phase 0 item 9.
13. [ ] **`amid`.**
    - The Linux daemon and command-line interface.
    - Identity keys generated and kept on the device (§5).
    - Configuration for interfaces, region and inbound capacity.
    - Status, plus send and subscribe for testing.
14. [ ] **Interop suite.** Announces, links and single packets against the pinned reference over TCP and UDP. COMPAT-1. Turn on `--require-tests` in `just check`.
15. [ ] **Real hardware (human runs it; agent writes the tooling).** At least three RNodes and two Raspberry Pis. Publish throughput and latency per LoRa setting (§15), because Kizuna's design depends on them. Agents never transmit on real radios unless the human asks (agent guide, rule 7).

Items 7 and 11, and the TCP and UDP half of 5, can run in parallel once 6 lands. Item 8 needs 7; items 9 and 10 need 8; item 12 needs 9 and 10.

## Open questions

- **Store-and-forward.** §10 lists it as a delivery mode, but §16 doesn't put it in Phase 1. Is it in Phase 1 or later?
- **Async runtime.** Which one? This affects `amid`, `ami-iface` and the shape of `Inbound`.
