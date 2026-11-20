# ADR 0006: Android reaches the node through UniFFI over `ami-runner`

Status: accepted (2026-11-20). UniFFI was chosen by the human on 2026-11-19. The human applied the spec §3 change on 2026-11-19 and approved UniFFI's crates in the cargo-deny policy on 2026-11-20 (D72).

## Context

Phase 2 puts Ami on Android: a client, and a relay while charging (spec §14, §16). The pieces are:

- **`ami-ffi` exists but is empty.** Spec §3 lets it depend on `ami-core` only, which holds the §12 API but runs nothing. A node needs a driver, interfaces, keys and an emission-time store, and those live in `ami-runner` (D41). D11 noted the gap.
- **ADR 0003 keeps Tokio's runtime in `ami-iface`, `ami-runner` and `amid`.** The futures the §12 API returns need no runtime, so a foreign caller can poll them on its own executor. `Node::start` does need a Tokio runtime in the caller's context.
- **There are two kinds of caller on a phone:**
  - **Rust applications, such as Kizuna's ledger, compiled for Android.** These link `ami-runner` in-process, as on Linux (D11). They need Ami's crates to build for the Android targets, and nothing from `ami-ffi`.
  - **Kotlin code:** an Android app's UI and services, the interop tooling (item 11), and whatever starts the node and passes it the phone's state.
- **The §12 API is shared with Kizuna and doesn't change for Android** (Phase 2 checklist, "Decided").
- **UniFFI's MPL-2.0 licence exceptions are already approved** (2026-11-09), and the Android targets are in the cargo-deny graph. The crates themselves still need `[bans] allow` entries.

## Decision

1. **UniFFI for Kotlin, using its proc-macros, with no UDL file.** Swift comes with iOS in Phase 4, from the same exports. WASM in Phase 3 can't use `ami-runner` (Tokio's networking doesn't run in a browser), so it gets its own crate or feature then.
2. **`ami-ffi` depends on `ami-core`, `ami-iface` and `ami-runner`.** It needs no Tokio of its own. It uses `ami-iface` only for interface settings, such as `TcpConfig`. This is a spec §3 change (below).
3. **The §12 API crosses unchanged, as UniFFI objects:**

   | §12 | Kotlin |
   | --- | --- |
   | `Network` | An `AmiNetwork` object: `localIdentity`, `maxPayload`, a suspending `send`, a suspending `sendGroup` (still `Unsupported` until Phase 3), `subscribe`, `linkQuality` |
   | `SendReceipt` | An object with `delivery()` and a suspending `delivered()` |
   | `Inbound` | An object with `tryRecv()`, a suspending `recv()`, and its queued and dropped counts |
   | `SendError`, `Delivery`, `Priority` | Kotlin enums and errors, one case each |
   | `Destination`, `IdentityHash` | 16-byte arrays, checked for length on the way in |

   Async methods export without a UniFFI runtime attribute. ADR 0003 rule 5 means they need none, and Kotlin coroutines poll them.
4. **Running the node is `ami-ffi`'s own surface, outside §12:** an `AmiNode` object.
   - It starts from a data directory and options.
   - It registers aspects, listens and dials over TCP and UDP, and shuts down.
   - Later items add Bluetooth (item 8) and turning relaying on and off (item 10).
5. **The runtime lives in `ami-runner`, not in the bindings.** `ami-runner` gains a way to start a node on a thread of its own, which runs a current-thread Tokio runtime until the node shuts down; dropping the node stops the thread. `ami-ffi` calls that, so no Tokio type or feature reaches it. A Rust application that already runs Tokio keeps using `Node::start`.
6. **Keys and the emission-time store come from the data directory the app passes,** usually its private files directory. They use `ami-runner`'s existing `keys` and `emission` modules and their checks (D10, D58).
   - Android gives each app its own user and a private directory, so the ownership and mode checks hold as on Linux.
   - Secrets never cross the boundary: there is no export, and Kotlin never sees key bytes.
   - The Android keystore (item 9) is a later decision. Until then, keys are kept as D10 keeps them.
7. **There are no callbacks from Rust into Kotlin in Phase 2.** Kotlin pulls with `recv` and `delivered`. This keeps foreign code off the driver's thread and out of the engine's lock. Bluetooth's direction is set by its own ADR (item 3).
8. **The Android build** cross-compiles `ami-ffi` for `aarch64-linux-android`, `armv7-linux-androideabi` and `x86_64-linux-android`, and generates the Kotlin with `cargo xtask bindgen`, UniFFI's generator (D72).
   - It runs as a separate `just` recipe, `just android`, that needs the Android NDK but no device (item 7). `just check` lints `ami-ffi` for each Android target without the NDK (`android-check`).
   - The API vectors (API-2) run through the bindings where a host JVM allows.

## Consequences

- **Spec §3:** `ami-ffi` may depend on `core, iface, runner`. Its 1,000-line budget stands until the bindings show it's short. The human applies this patch.
- **The cargo-deny policy** approves UniFFI's crates and what they bring, each pinned to a major version with a reason. The generator, `uniffi_bindgen`, and its crates are approved for xtask only (D72).
- **`check-arch` for third-party crates (D69)** landed with that approval. Tokio's runtime stays in `ami-iface`, `ami-runner` and `amid`, so `ami-ffi` can't pull it in itself, and UniFFI's own `tokio` feature is banned (D72).
- **`ami-runner`** needs the own-thread start, and must build for the Android targets. Its `keys` and `emission` modules are Unix-only today (D10), and Android is a Unix.
- **Kizuna on Android** links `ami-runner` directly and doesn't need this crate. It only needs the Android builds to keep passing.

## Not verified

- UniFFI's async support with Kotlin coroutines, on a device or an emulator.
- That the libraries link with the NDK and load on a device. `ami-ffi` and everything under it compile and pass Clippy for the three Android targets (2026-11-20); `ami-iface`'s `serial` feature stays off there.
- Android's background-execution limits on a node thread. Relaying while charging (item 10) will need a foreground service, which is the app's concern, not this crate's.
