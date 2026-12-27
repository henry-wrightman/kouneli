# Testing routine

Agreed with the human on 2026-11-18, for Kouneli and Ithrane alike. The full suite was running at every stop in both repositories, and their heavy runs overlapped on one machine, so a pull request's checks took 90 minutes or more. The routine below runs each tier as often as it is useful, and no more.

## Tiers

| Tier | When | What |
| --- | --- | --- |
| `just quick` | While iterating | Format, Clippy, harness checks, and the unit tests (`--lib`) of the crates changed since `origin/main` |
| `just done` | Before calling a change finished; needs `python3` | `quick`, or less if only Markdown changed, or nothing if this tree already passed |
| `just feature [crates]` | When a piece of a feature is done, before a review | `quick`, then every test of the changed crates, or of the ones named |
| `just check` | Once per pull request, inside `gate`. Needs `rustup`, `cargo-deny`, and what the browser tiers below need | Format, Clippy, harness checks, docs, every test of every crate, the supply chain, Clippy on `kouneli-ffi` for each Android target (`android-check`), Clippy on the engine and the browser node for WebAssembly (`wasm-check`), the browser node's tests there (`wasm-test`), its JavaScript bindings' tests under Node (`js-test`), its kept identities in headless Chrome (`browser-test`), and the API vectors through browser nodes and a real gateway (`vectors-browser-test`) |
| `just gate [base]` | Once per pull request, after its reviews. Needs `cargo-mutants` too | `check`, then mutation testing of the protocol code changed since `base` |
| `just wasm-test` | Inside `check`; alone when `kouneli-wasm` changes. Needs Node 22 or later and `wasm-bindgen-test-runner` at the lockfile's `wasm-bindgen` version | The browser node's tests in WebAssembly, under Node (D139) |
| `just js-test` | Inside `check`; alone when `kouneli-js` or `kouneli-wasm` changes. Needs what `wasm-test` needs; `wasm-bindgen` comes with `wasm-bindgen-cli` | The JavaScript bindings' tests, through the JavaScript `wasm-bindgen` writes, under Node's test runner (D140) |
| `just browser-test` | Inside `check`; alone when `kouneli-wasm`'s storage changes. Needs what `wasm-test` needs, Chrome, and `chromedriver` for it | Kept identities in headless Chrome: IndexedDB and Web Locks, which Node lacks (D141) |
| `just vectors-browser-test` | Inside `check`; alone when `kouneli-vectors`, `kouneli-wasm` or the gateway changes. Needs what `browser-test` needs, and `python3` to pick a free port | The API vectors in headless Chrome, through browser nodes and a `kounelid` gateway started for each vector file (D142) |
| `just interop` | When the wire format or the daemon changed | The interop suite against the pinned reference (ADR 0004) |
| `just kotlin-check` | When the bindings or the vectors change; needs a JDK 17 or later | The API vectors (API-2) through the generated Kotlin on the host JVM, with the pinned Gradle wrapper (ADR 0008) |
| `just android-library` | When `android/kouneli` or the bindings change; needs a JDK and the Android SDK at `ANDROID_HOME` | The Android library's unit tests and lint, and its AAR (ADR 0007, 0009) |
| `just interop-android SERIAL [python]` | When the bindings, the library or the protocol change; needs the NDK, an emulator for UDP, and the reference | The Phase 1 interop suite with Kouneli in the rig app on that device (ADR 0010) |
| `just interop-ble A B` | The same, with two phones | Kouneli to Kouneli over Bluetooth LE between the two phones (D71) |
| `just android [api]` | When an Android app needs the libraries; needs the Android NDK at `ANDROID_NDK_HOME` | `kouneli-ffi` built for each Android target, and its Kotlin, in `target/android` (ADR 0006) |
| QA session | At milestones the human plans | Full mutation testing, the interop suite with `--test-threads 1`, and an Ithrane devnet run, then the fixes they need |

**Most of Kouneli's tests are integration tests** in each crate's `tests/` directory, not unit tests. So `quick` checks little beyond lints and the harness, and `feature` is the tier that runs a change's tests. Run it before every review.

## Rules

- **While iterating, run the one test you're changing:** `cargo test -p <crate> --all-features --test <file> <name>`. Use `--all-features`, as every tier does, so cargo reuses one set of builds. Don't run a heavier tier to check a small fix.
- **Run `just done` before calling a change finished.** Claude Code's Stop hook runs it by itself; people and other agents run it by hand. It skips the run if nothing changed since the last green one (`target/.quick-green`). When only Markdown outside `spec/` changed, since that run or since the branch left `origin/main`, it runs only the checks that read Markdown: `cargo xtask check-docs`, `check-owners`, `check-lints` and `check-size`. Don't also run the full suite before stopping, and don't run `just quick` for a change that is only docs.
- **Reviews come before the heavy tiers,** so their fixes don't make you run them again. Run `gate` once, after the last review round. After that, rerun only what a later change touches: its crates with `feature`, and `interop` if the wire format or the daemon changed.
- **Heavy runs take one lock** (`tools/testing/heavy.sh`), shared by every Rust repository on the machine at `~/.cache/rust-heavy.lock`. Kouneli's and Ithrane's full suites queue instead of overlapping. `check`, `feature`, `gate`, `mutants` and `interop` take it themselves.
- **Mutation testing** covers the protocol crates (spec §15's `kouneli-wire`, `kouneli-route` and `kouneli-link`, plus `kouneli-node`, `kouneli-delivery` and `kouneli-mode`) changed since the base, on the diff only, at `--jobs 2` at most. `kouneli-delivery`'s state machines are mostly tested through the engine, so its mutants run in a pass of their own against `kouneli-node`'s tests too. Add new files to git first: the diff leaves out untracked ones. To recheck a gap you closed, run one function: `cargo mutants -p <crate> -f <file> --re <name>`.
- **A test that fails under load but passes alone** is noted in the PR as a flake, not chased with reruns of the whole tier.

## Build profiles

- **Dependencies are built optimized in every build** (`[profile.dev.package."*"]`, `opt-level = 2`). They change rarely, and signing and verifying dominate the simulator and interop tests.
- **The heavy tiers build tests with the `sim` profile:** Kouneli's crates at `opt-level = 1`, with overflow checks and debug assertions on, as in dev.
- **`quick` stays unoptimized,** so an edit rebuilds fast.

## QA sessions

At milestones, Kouneli and Ithrane get a planned block, one repository at a time: each Ithrane re-pin of Kouneli, the end of Ithrane's item 17d, and the end of Phase 1. In it:

- full mutation testing of the protocol crates;
- the interop suite with `--test-threads 1`;
- an Ithrane devnet run over Kouneli;
- fixing what these find.

Pull requests between milestones pay only for their own `gate`.
