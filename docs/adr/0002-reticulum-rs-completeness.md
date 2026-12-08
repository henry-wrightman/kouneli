# ADR 0002: Reticulum-rs is not complete enough for Phase 1

Status: accepted (2026-11-10). It replaces the Phase 1 part of ADR 0001's decision, which was to use Reticulum-rs, and moves ADR 0001's license review to before Phase 1. The rest of ADR 0001 stands.

## Context

ADR 0001 and spec §4 make the Phase 1 backend depend on a Phase 0 check: Reticulum-rs must support announces, links and RNode LoRa interfaces at a pinned version. This ADR records that check. The evidence comes from reading the source, not the README. Repository and crates.io data were read on 2026-11-10.

**What was examined**

- **Crate `reticulum` 0.1.0 on crates.io.** This is the newest version. It was published 2025-10-14 under MIT, and the crate's SHA-256 is `d838809ab28f9bfa5354b3397bcfc2b4a7a7258e98d9ed2b18a6e39437b00202`. It is built from tag `v0.1.0` (commit `9eaff04`) of `github.com/BeechatNetworkSystemsLtd/Reticulum-rs`. The earlier 0.0.1-alpha.1 (2024) is an experimental crate by another publisher.
- **That repository's `main` branch at `151e3b6` (2026-08-22).**
  - It is 186 commits ahead of `v0.1.0`, with no release since then.
  - It has 28 open issues and 21 open PRs, and it is not archived.
  - `src/lib.rs` describes the project as a port of the Python reference implementation.
- **Other Rust Reticulum crates** were not examined in depth. Most are `EPL-2.0 OR GPL-2.0-or-later`, which `deny.toml` does not allow. `reticulum-sdk` (MIT) was not examined.

**Findings**

Paths are relative to the crate or the repository root. Everything in this table comes from reading the code.

| Feature | 0.1.0 (pinnable) | `main` at `151e3b6` (not released) |
| --- | --- | --- |
| Announces: signature | Checked by `DestinationAnnounce::validate` (`src/destination.rs`). Nothing checks that the packet's destination hash matches the announced key and name. The caller files the result under the packet's destination, so any key can announce any address. | Same gap (`reticulum-core/src/destination.rs`). Here the result also updates the path table. |
| Announces: forwarding, path table | Missing. `PathTable` is never filled and contains `todo!()`. `create_retransmit_packet` is never called. With `broadcast` set, every packet is re-sent unchanged to all other interfaces: hops are not increased and duplicates are not suppressed (`src/transport.rs`). | Implemented: propagation, path table, path requests (`src/transport/`). Path entries never expire. There is no per-interface bandwidth cap for announces, only a per-destination rate limit. |
| Hop limit (128) | Missing. `PATHFINDER_M` is declared and never used. | Missing. `PATHFINDER_M` is still unused. `hops + 1` on a `u8` from the network overflows at 255: debug builds panic and release builds wrap (`announce_table.rs`, `path_table.rs`, `link_table.rs`). |
| Bounded state (spec §2, §8) | No. | No. Path, link, announce, path-request and rate-limit maps are unbounded. The rate limiter adds an entry for each new destination before the signature check, so unauthenticated packets can grow memory. |
| Links | Partial. Each link gets fresh X25519 and Ed25519 keys. Request, proof, proof check and keep-alive are in `src/destination/link.rs`. Keys are derived with HKDF-SHA256 salted with the link ID. The RTT packet (third step) is sent, but the receiving side ignores it. No tests. | Implemented, with RTT handling, teardown, message proofs, identify, channels and links across several hops. |
| Token format | AES-256-CBC with HMAC-SHA256, and AES-128 behind a feature (`src/crypt/fernet.rs`). The MAC tag is compared byte by byte with early exit, which is not constant-time. `encrypt` unwraps the padding result. | Same, in `reticulum-core/src/crypt/fernet.rs`. |
| Encrypted single packet | Missing. Inbound `Single` data ends at a `// todo` in `handle_data`. The outbound `Identity::encrypt` is never called. With default features it would panic: a 64-byte key is split 16/48 into 32-byte buffers. It also ignores the ephemeral key it generates. | Partial. Inbound `Single` data reaches the application without being decrypted. `Identity::encrypt` is unchanged and still never called. |
| Chunked transfer, store-and-forward | Missing. | Missing. A `save-and-forward` branch exists but is not merged. |
| Interfaces | TCP client and server, UDP, and Kaonic (a radio reached over gRPC). The README lists serial, but the source has no serial interface. | TCP client and server, UDP. Kaonic was removed. |
| RNode LoRa (USB serial, Bluetooth) | Missing. | Missing. The daemon accepts an `RNodeInterface` config and logs "not yet supported" (`reticulum-daemon/src/main.rs`). No issue or PR covers RNode. Issue #87 asks for direct SX1262 SPI instead. |

**Rule 3 and spec §9 checks.** The code has many `unwrap`, `expect` and `todo!` calls outside tests: about 39 in 0.1.0 and about 50 on `main` (rough count). `DerivedKey` holds secrets in a plain array that is not zeroized.

**Tests and interop**

- **0.1.0** has 10 unit tests and 2 integration tests, and none of them covers links.
  - The unit tests cover packet serde, announces, Fernet and hex encoding.
  - `tests/hop_test.rs` asserts nothing.
  - Nothing tests interop with Python Reticulum.
- **`main`** adds asserting tests for path requests, remote links, channels and duplicate dropping.
  - `tests/python.rs` adds 5 tests against Python Reticulum: announce, link client and server, identify client and server. They sit behind the `python-tests` feature.
  - CI runs them against an unpinned `git clone` of the Python repository.
- **Neither version names the Reticulum protocol version it targets.**

**Dependencies.** In a throwaway copy of the workspace, adding `reticulum = "=0.1.0"` to `kouneli-core` brings in about 150 third-party crates, including tokio (`full`), tonic and prost, and env_logger. tonic and prost are gRPC crates used only for Kaonic. Its `build.rs` runs `tonic-build`, which needs `protoc`.

`cargo deny check` results:

| Check | Result |
| --- | --- |
| Licenses | ok |
| Advisories | ok |
| Sources | ok |
| Bans | failed |

The bans check fails because 128 crates on Kouneli's target platforms, including `reticulum` itself, are not on the approved list. It also finds duplicate versions of `getrandom`, `socket2` and `syn`. `main` could only be used as a git dependency, and `deny.toml` denies unknown git sources.

## Decision

Recommended answer to the spec §17 open decision: **do not use Reticulum-rs in Phase 1.** Kouneli implements the Reticulum-compatible protocol itself from Phase 1.

- **0.1.0 completes none of the three required parts.** It has no routing or hop limit, no complete link handshake, no encrypted single-packet delivery and no RNode interface.
- **`main` has routing and links but is still short.** It is unreleased and has no RNode interface, hop limit, single-packet encryption, bounded state or destination binding.
- **A hybrid is also rejected.** In a hybrid, Kouneli would keep 0.1.0 or a fork of `main` and add the missing parts in `kouneli-wire` and `kouneli-link`. That would bring in about 150 unapproved crates and a `protoc` build step. It would also keep the panic paths, the unbounded tables, the unbound announces and the non-constant-time MAC check, all of which conflict with spec §2, spec §9 and AGENTS.md rule 3.
- **The backend trait from ADR 0001 stays.** Kouneli's own implementation becomes its first real backend, alongside the simulator.

## Consequences

- **Phase 1 implements the protocol across four crates:**
  - packets in `kouneli-wire`
  - announces and path tables in `kouneli-route`
  - links in `kouneli-link`
  - the RNode serial and Bluetooth driver in `kouneli-iface`
- **The spec needs changes, which only the human can make:**
  - §3 diagram
  - §4 backend table and fallback rule, which names only `kouneli-wire` and `kouneli-link`
  - §16 rows for Phase 1 and Phase 2. The Phase 2 gate said "without Reticulum-rs" and is replaced by interop on Android and over Bluetooth plus the PRIO-1 tests.
  - §17 row
- **Kouneli must choose and pin its own Python Reticulum release for interop tests** (spec §4, §15).
- **Reticulum-rs describes itself as a port of the reference implementation, so it is treated as possibly derived from it.** No code or text is adapted from it unless the spec §17 license review allows it. It may be run as a separate program to observe behavior, for example as an extra interop peer, but never added as a Cargo dependency.
- **The spec §17 license review moves to before Phase 1,** because Kouneli's own implementation now starts then.
- **Phase 1 grows by roughly the work Phase 2 had planned.** Ithrane's API (spec §12) is unaffected, but the real-radio measurements that Ithrane's design needs (spec §15) will come later.
- **Revisit this decision before Phase 1 work on `kouneli-route` starts,** if a tagged release meets all of these:
  - adds an RNode interface
  - adds encrypted single-packet delivery
  - enforces hop limits and destination binding
  - bounds its state
  - has a dependency set that can pass `deny.toml`

## Not verified

- **Nothing in Reticulum-rs was built or run.** The panics, the forged-announce issue, the timing leak and the unbounded growth are all from reading the code.
- **Interop with Python Reticulum was not tested here,** and `main`'s CI results were not checked.
- **Strict parsing (spec §6) and byte-level encoding compatibility were not checked.**
