# ADR 0003: Tokio for I/O, kept out of the protocol crates and the public API

Status: proposed (2026-11-10). It becomes accepted when the human approves `tokio` in `deny.toml`.

## Context

Phase 1 needs asynchronous I/O for TCP, UDP, RNode over USB serial and the `kounelid` daemon (spec §14, §16). Several constraints shape the choice:

- **The public API is async.** Spec §12 writes `send` and `send_group` as `async fn` and `subscribe` as returning a bounded stream, `Inbound`.
- **Ithrane runs without a runtime today.** Its placeholder `Inbound` in `kz-net` is a plain bounded queue with `try_recv`, and `kz-sim`'s network futures are always ready (`kz-sim/src/net.rs`). A runtime type in §12 would force one on Ithrane and its tests.
- **`kouneli-sim` must stay deterministic** (spec §15). It controls time itself, and time never goes backwards. Spec §3 lets it depend on every crate, and §12 requires the same API in the simulator and the real backends, so whatever `kouneli-core` depends on, the simulator inherits.
- **Later platforms differ.** Android in Phase 2 goes through UniFFI. Browsers in Phase 3 go through WASM and a WebSocket gateway, where Tokio's networking does not run. iOS comes in Phase 4. `kouneli-ffi` builds on `kouneli-core` for all of them.
- **Every queue on a network path is bounded** (spec §2, agent guide rule 3). `clippy.toml` already bans the unbounded channel constructors of Tokio and the other common channel crates.

The options were Tokio, a smaller runtime such as smol, leaving the runtime entirely to the caller, and plain threads with no async.

## Decision

1. **The protocol crates use no runtime.** `kouneli-types`, `kouneli-crypto`, `kouneli-wire`, `kouneli-route` and `kouneli-link` do no I/O and read no clock. They take bytes and the current time as inputs and return what to send and when to wake next. `kouneli-sim` and the real backend drive the same code.
2. **`kouneli-core` is executor-agnostic.** It may use Tokio's `sync` feature (bounded channels, `Notify`), which doesn't need a running Tokio runtime, and nothing else from Tokio. It spawns no tasks and owns no timers or sockets. Whoever drives it supplies the current time and the interfaces: `kouneli-sim` with its simulated clock, `kounelid` with real ones. `kouneli-core` doesn't depend on `kouneli-iface`. `kounelid` connects them.
3. **Tokio's runtime (`rt`, `net`, `time`) is used only in `kouneli-iface` and `kounelid`.** Only the features in use are enabled, never `full`. Every channel is bounded.
4. **RNode serial uses `serialport` on its own blocking thread,** bridged to the async side by bounded channels. This avoids adding `tokio-serial` and `mio-serial`. It sits behind a feature of `kouneli-iface` that `kounelid` turns on, so builds for mobile and WASM don't link it.
5. **No Tokio type appears in the public API.** `Inbound` keeps a non-blocking `try_recv`, as in Ithrane's placeholder, and adds an `async fn recv` that works on any executor. The futures returned by `send`, `send_group` and `recv` must not need a Tokio runtime in the caller's context: no spawning and no Tokio timers inside them.

Tokio is chosen over the alternatives because:

- it has the widest use and review in Rust networking
- UniFFI supports it for async bindings, which Phase 2 needs
- the protocol crates and `kouneli-core` stay free of any runtime under every option, so the runtime reaches only `kouneli-iface` and `kounelid`, and the simulator stays deterministic

## Consequences

- **The human approves `tokio`, `serialport` and their transitive crates in `deny.toml`** with major-version pins and reasons. The MPL-2.0 exception covers `serialport` itself, not what it pulls in, such as udev bindings on Linux. The exact lists come from `cargo deny` once the dependencies are added.
- **The browser client in Phase 3 needs its own interface layer** over WebSocket. Because `kouneli-core` has no Tokio runtime, that layer can drive it without changes.
- **`check-arch` does not yet stop the protocol crates or `kouneli-core` from depending on Tokio's runtime.** Extending it to third-party crates and features is a harness change, which only the human can make after the lock. *Since D72 it does: Tokio's runtime only in `kouneli-iface`, `kouneli-runner` and `kounelid`, and `kouneli-core` on `sync` alone.*
- **Spec §12 doesn't list `Inbound`'s methods.** Adding `try_recv` and `recv` there is a §12 change, which needs the human and Ithrane before `kouneli-types` implements it.

## Amendment, 2026-11-15

The node runner moved out of `kounelid` into its own crate, `kouneli-runner` (decision register D41). It drives `kouneli-core` and `kouneli-node` over `kouneli-iface` interfaces and is what applications link in-process. `kounelid` is now the daemon around it. Read "`kounelid`" above as "`kouneli-runner` and `kounelid`" wherever it is about the runtime: Tokio's runtime is used only in `kouneli-iface`, `kouneli-runner` and `kounelid`.

## Not verified

- Tokio's and `serialport`'s transitive dependencies were not checked against `deny.toml`, including duplicate versions.
- Tokio's `sync` feature was not built for `wasm32-unknown-unknown`.
- UniFFI's Tokio support was not tried on Android.
