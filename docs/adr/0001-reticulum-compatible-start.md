# ADR 0001: Start compatible with Reticulum, behind a replaceable backend

Status: accepted (2026-11-10). Its aim of working with Reticulum networks is superseded by ADR 0019. Partly superseded by ADR 0002: Phase 1 does not use Reticulum-rs, and the license review moves to before Phase 1.

## Context

Reticulum already solves routing over very slow links, announcements under bandwidth caps, encrypted links and delivery to offline nodes, with years of field use. Its reference implementation is Python, its lead developer stepped back from public involvement around December 2025, and its license adds clauses that are not standard open source. A Rust port, Reticulum-rs, exists under the MIT license.

## Decision

Kouneli exposes its own stable public API. Internally, Phase 1 uses Reticulum-rs, pinned to one version, behind a backend trait. Phase 2 replaces it with Kouneli's own implementation of the same wire protocol. Kouneli may later add its own extensions or format if Ithrane needs them.

## Consequences

- Ithrane depends only on Kouneli's API, so backends can change without touching Ithrane.
- Existing RNode radios and Reticulum networks work from the start.
- Kouneli must not copy code or text from the reference implementation, and the license question needs review before Phase 2.
- Reticulum-rs completeness must be checked in Phase 0. If it is missing links, announces or LoRa support, Kouneli implements those parts itself.
