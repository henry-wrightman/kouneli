# Phase 1 checklist

Goal (spec §16): Kouneli's own Reticulum-compatible backend behind the public API in spec §12, over TCP, UDP and LoRa through RNode, with a Linux daemon.

**Gate:** the interop suite passes against the pinned reference Reticulum (COMPAT-1), and every invariant names a passing test (`--require-tests` on). Both hold. Real-radio measurements moved to before Phase 3's field test (spec §15, §16, decision register D69), so item 15 is no longer part of this gate.

**MVP first:** items 4–14 over TCP and UDP, without RNode, then the RNode half of item 11 with the radio off. The decisions behind this cut, and everything deferred past it, are in `docs/decision-register.md`.

## Before protocol code (human)

1. [x] **Harness lock:** create `.harness-locked`. Phase 0 items 1 (branch protection) and 10 (heartbeat) can follow.
2. [ ] **License review** of the reference implementation (spec §4, §17). Deferred until before a public release; the §17 default holds until then (decision register).
3. [ ] **Dependency approvals** in `deny.toml`, each pinned to a major version with a reason. The crates are chosen in decision register D2 and D4; each crate's first PR carries the patch:
   - Crypto (§9), only inside `kouneli-crypto`: X25519, Ed25519, AES-256-CBC, HMAC-SHA256, HKDF, SHA-256, a CSPRNG, zeroizing secrets and constant-time comparison.
   - `bytes`, for the §12 API.
   - `tokio` 1.x (ADR 0003): the runtime in `kouneli-iface` and `kounelid` only; `kouneli-core` gets just its `sync` feature.
   - `serialport` for RNode, on its own blocking thread behind an `kouneli-iface` feature (ADR 0003). Its MPL exception doesn't cover its transitive crates.
   - `toml` and `serde`: approved "xtask only" today. Shipping them in `kounelid` means rewriting those reasons; the vector runner only needs a dev-dependency. Also `tracing`, and `proptest` for tests.

## Work (agent unless marked; one concern per PR)

4. [x] **Reference pin (ADR 0004).** Pinned `rns` 1.6.0 for interop, and recorded from its public descriptions only (§4) the facts the spec marks *verify*:
   - identity and destination hash sizes (§5)
   - header layout and the 500-byte packet limit (§6)
   - the token format (§9)
   - **Ithrane depends on two of these.** It caps every one-packet message at 380 bytes, assuming about 465 bytes of payload in an encrypted single packet. It also keeps votes at about 100 bytes to fit a 124-byte LoRa frame. Send Ithrane the pinned payload size, and flag anything that breaks either assumption.
5. [x] **Interop rig.** Run the pinned reference daemon as a separate program, never a Cargo dependency, so tests can exchange packets with it. Install it with hash checking (ADR 0004). Add a nightly CI job for it. COMPAT-1.
   - Confirm every fact ADR 0004 marks *observe*, from captured packets. These include the name-hash length, the hash inputs, the link payload, HKDF parameters, context values, how announces are ordered, and where stamps sit.
   - Save known-answer values for items 7 and 8.
   - **Done:**
     - the rig and the TCP and UDP captures (D49). `.github/workflows/nightly.yml` runs it, though CI is off for now, so it runs by hand;
     - a transport node's relaying and announce ordering (ADR 0004, D58);
     - stamps and link costs with default settings, with stamping on and with enforcement on (ADR 0004, `interop_costs`);
     - known-answer values from `interop/known_answers.py`.
   - **Deferred (D69):** two relay behaviours in ADR 0004, "Still to observe": why a transport node relays only some announces it takes, and how a new connection per announce changes which it drops. Neither is needed for the interop suite, which passes.
6. [x] **`kouneli-types`.** Identity hashes, destinations, aspects, priority classes and limits. Also the §12 types that carry no payload: `SendError`, receipts and `LinkQuality`. `kouneli-types` depends on nothing (§3).
7. [x] **`kouneli-crypto`.** Thin wrappers over the approved libraries:
   - secrets are zeroized and never logged
   - MAC comparison runs in constant time
   - known-answer tests use values produced by the reference
   - CRYPTO-1 helpers
   - Known-answer tests use values the reference produced (`tests/reference_kat.rs`, ADR 0004).
8. [x] **`kouneli-wire`.**
   - Strict packet parsing and encoding (§6): reject oversize input before allocating, and reject unknown flags and trailing bytes.
   - Announce encoding and verification: destination binding, then signature.
   - Packet hashes.
   - A fuzz target and a round-trip property test for every parser. WIRE-1, WIRE-2, WIRE-3, the wire half of ROUTE-1.
9. [x] **`kouneli-route`.**
   - Announce handling.
   - Path tables with the 128-hop limit and expiry.
   - A capped share of bandwidth for announces.
   - Bounded tables with eviction by age and priority.
   - Sender scores (§8).

   RES-1, ROUTE-1.
10. [x] **`kouneli-link`.**
    - The three-packet link handshake with forward secrecy.
    - Encrypted single-packet delivery.
    - Links with acknowledgements.
    - Signed delivery receipts.
    - Chunked transfer (§9, §10), in its own crate, `kouneli-transfer` (decision register D26).
    - Chunked transfers over links wait for Ithrane's measured sync times (D32), in the deferred table. Delivery status on `SendReceipt` is in (D61).
11. [x] **`kouneli-iface`.**
    - TCP and UDP broadcast for the MVP, then RNode over USB serial.
    - The largest payload per interface.
    - Region radio limits (§7, RADIO-1).
    - No encrypted traffic on amateur-band interfaces (CRYPTO-1).
    - **Done:** TCP and UDP (D27, D28); RNode with the radio off, its region limits, transmit gate and the amateur-band refusal (D53–D57, D64–D67). Turning the radio on waits for real hardware (ADR 0005, D69).
12. [x] **`kouneli-core`.**
    - The internal backend trait.
    - The Reticulum-compatible backend, and `kouneli-sim` as a second backend.
    - `Inbound` with the §12 drop and order rules, a non-blocking `try_recv` and an `async fn recv` that works on any executor (decision register D5). This needs the §12 change from the human, agreed with Ithrane, first. Ithrane then swaps out its placeholder copy.
    - The §12 `Network` implementation. `send_group` returns `SendError::Unsupported` until Phase 3 (decision register D6).
    - A runner for `spec/vectors/` against both backends: API-1, API-2, RES-1, PRIO-1. This closes Phase 0 item 9.
13. [x] **`kounelid`.**
    - The Linux daemon and command-line interface.
    - Identity keys generated and kept on the device (§5).
    - Configuration for interfaces, region and inbound capacity.
    - Status, plus send and subscribe for testing.
    - Inbound capacity: `--inbound-messages`, `--inbound-bytes` and `--aspect-messages` (spec §12, D8).
    - **Done:** region settings, with the RNode flags (D68).
14. [x] **Interop suite.** Announces, links and single packets against the pinned reference over TCP and UDP. COMPAT-1. Turn on `--require-tests` in `just check`.
    - The suite passes over TCP and UDP, through a transport node, and against destinations that use stamps. `just check` runs the harness checks with `--require-tests`, so every invariant names a test.
15. [ ] **Real hardware (human runs it; agent writes the tooling).** *Moved to before Phase 3's field test (spec §16, D69).* At least three RNodes and two Raspberry Pis. Publish throughput and latency per LoRa setting (§15), because Ithrane's design depends on them. Agents never transmit on real radios unless the human asks (agent guide, rule 7).

Items 7 and 11, and the TCP and UDP half of 5, can run in parallel once 6 lands. Item 8 needs 7; items 9 and 10 need 8; item 12 needs 9 and 10.

## Decided

- **Store-and-forward is not in Phase 1.** The interop gate doesn't test it, and Ithrane catches up through its own `sync` class. It moves to Phase 3, next to group delivery and the Ithrane field test, once the human applies the §16 change.
- **Async runtime: Tokio, with the runtime only in `kouneli-iface` and `kounelid`** (ADR 0003). `kouneli-core` uses only Tokio's `sync` primitives, so `kouneli-sim` stays deterministic. The protocol crates and the §12 public API use no runtime.
