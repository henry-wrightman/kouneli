# Kouneli development commands. `just done` before calling a change finished;
# CI runs `just check`.

# Lint levels come only from the workspace config; flags from the environment
# could lower them (for example `--cap-lints warn`).
export RUSTFLAGS := ""
export CARGO_ENCODED_RUSTFLAGS := ""
export RUSTDOCFLAGS := "-D warnings"

# The Android targets `kouneli-ffi` builds for (ADR 0006).
android_targets := "aarch64-linux-android armv7-linux-androideabi x86_64-linux-android"

# List the recipes.
default:
    @just --list

# Testing routine (docs/testing.md): `quick` while iterating, `done` before
# calling a change finished, `feature` before a review, `check` and `gate`
# once per pull request. The heavy tiers take one lock shared with every Rust
# repository on the machine (tools/testing/heavy.sh), so suites queue, not
# overlap.

# Before calling a change finished: `quick`, or less if only Markdown changed,
# or nothing if this tree already passed. Claude Code's Stop hook runs it.
done:
    @python3 xtask/scripts/done.py

# While iterating: format, lints, harness checks, and the unit tests of the
# crates changed since origin/main.
quick: fmt-check lint xtask
    #!/usr/bin/env bash
    set -euo pipefail
    crates="$(tools/testing/changed-crates.sh | tr '\n' ' ')"
    if [ -z "${crates// /}" ]; then echo "quick: no crate changed"; exit 0; fi
    args=(); for c in $crates; do args+=(--package "$c"); done
    cargo test --lib --all-features --locked --quiet "${args[@]}"

# Before a review: `quick`, then every test of the changed crates, or of the
# ones named. A change to a crate others depend on runs only its own tests
# here; `check` runs everyone's. Heavy: takes the lock.
feature *crates: quick
    #!/usr/bin/env bash
    set -euo pipefail
    crates="{{ crates }}"
    [ -n "$crates" ] || crates="$(tools/testing/changed-crates.sh | tr '\n' ' ')"
    if [ -z "${crates// /}" ]; then echo "feature: no crate changed"; exit 0; fi
    args=(); for c in $crates; do args+=(--package "$c"); done
    echo "feature: testing $crates"
    tools/testing/heavy.sh cargo test --profile sim --all-features --locked --quiet "${args[@]}"

# Once per pull request, inside `gate`: format, lints, harness checks, docs,
# every test, supply chain, and lints for Android. Heavy: takes the lock.
check:
    tools/testing/heavy.sh just _check

_check: fmt-check lint xtask docs test deny android-check wasm-check wasm-test js-test browser-test vectors-browser-test

# Once per pull request, after its reviews: `check`, then mutation testing
# of the protocol code changed since `base`. The interop suite runs too when
# the wire format or the daemon changed: `just interop`.
gate base="origin/main":
    just check
    tools/testing/heavy.sh just mutants {{ quote(base) }}

# Mutation testing of the protocol crates (spec §15, plus kouneli-node,
# kouneli-delivery and kouneli-mode) changed since `base`, at two jobs at most. New
# files must be added to git first. kouneli-delivery's and kouneli-mode's state
# machines are partly tested through the engine, so each one's mutants run
# against kouneli-node's tests too, in a run of its own: the test packages given
# apply to every mutant in a run.
mutants base="origin/main":
    #!/usr/bin/env bash
    set -euo pipefail
    from="$(git merge-base {{ quote(base) }} HEAD)"
    mkdir -p target
    git diff "$from" > target/mutants.diff
    args=()
    engine_tested=()
    for c in $(tools/testing/changed-crates.sh {{ quote(base) }}); do
        case "$c" in
            kouneli-wire|kouneli-route|kouneli-link|kouneli-node) args+=(--package "$c") ;;
            kouneli-delivery|kouneli-mode) engine_tested+=("$c") ;;
        esac
    done
    if [ ${#args[@]} -eq 0 ] && [ ${#engine_tested[@]} -eq 0 ]; then echo "mutants: no protocol crate changed"; exit 0; fi
    if [ ${#args[@]} -gt 0 ]; then
        cargo mutants --in-diff target/mutants.diff --jobs 2 "${args[@]}"
    fi
    for c in ${engine_tested[@]+"${engine_tested[@]}"}; do
        cargo mutants --in-diff target/mutants.diff --jobs 2 --package "$c" \
            --test-package "$c" --test-package kouneli-node
    done

# Fail if any file isn't formatted.
fmt-check:
    cargo fmt --all --check

# Clippy with the workspace lints, warnings denied, every feature and target.
lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Harness checks; PR size is measured against origin/main when it exists.
# Every invariant must name at least one test (Phase 1 item 14).
xtask:
    cargo xtask check-all --base auto --require-tests

# Build the API docs with warnings denied.
docs:
    cargo doc --workspace --no-deps --locked --quiet

# Every test, with the lightly optimized `sim` profile.
test:
    cargo test --workspace --all-features --profile sim --locked --quiet

# Licenses, approved crates and sources, against the committed lockfile.
# Works offline; advisories need the network, so they run in `deny-full`.
deny:
    cargo deny --locked --offline check bans licenses sources

# Every cargo-deny check, including advisories (fetches the advisory database). CI runs this.
deny-full:
    cargo deny --locked check

# Every fixture must be rejected by its check. Pass `--online` for the network ones.
fixtures *args:
    cargo xtask check-fixtures {{args}}

# Interop tests against the pinned reference Reticulum (ADR 0004, D49).
# Installs it by hash into target/interop/venv first. Pass the Python to use.
interop python="python3.12":
    #!/bin/sh
    set -eu
    python="$(sh interop/setup.sh {{python}})"
    KOUNELI_INTEROP_PYTHON="$python" tools/testing/heavy.sh cargo test -p kounelid --test 'interop*' --locked -- --ignored

# Format the code.
fmt:
    cargo fmt --all

# The API vectors (API-2) through the Kotlin UniFFI writes for `kouneli-ffi`, on
# the host JVM (ADR 0008): builds the host library, writes its Kotlin and the
# vectors' JSON into target/kotlin, and runs android/vectors with the pinned
# Gradle wrapper. Needs a JDK 17 or later (JAVA_HOME, or one macOS knows);
# no Android SDK or device.
kotlin-check:
    #!/usr/bin/env bash
    set -euo pipefail
    java_home="${JAVA_HOME:-$(/usr/libexec/java_home 2>/dev/null || true)}"
    [ -n "$java_home" ] || { echo "kotlin-check: set JAVA_HOME to a JDK 17 or later" >&2; exit 1; }
    case "$(uname -s)" in Darwin) ext=dylib ;; *) ext=so ;; esac
    out="$PWD/target/kotlin"
    cargo build -p kouneli-ffi --locked
    rm -rf "$out/bindings"
    cargo run -p xtask --features bindgen --locked -- bindgen --config crates/kouneli-ffi/bindgen.toml \
        --library "target/debug/libkouneli_ffi.$ext" --out "$out/bindings"
    cargo xtask vectors-json --out "$out/vectors.json"
    cd android
    JAVA_HOME="$java_home" ./gradlew --console=plain :vectors:test \
        -Pkouneli.bindings="$out/bindings" -Pkouneli.library="$out/../debug" -Pkouneli.vectors="$out/vectors.json"

# The Android library, android/kouneli (ADR 0007, 0009): the Kotlin UniFFI writes
# for `kouneli-ffi`, the Bluetooth LE transport and the start helper. Runs its
# unit tests and lint, and builds the AAR into android/kouneli/build/outputs/aar,
# with target/android/jniLibs inside when `just android` has built them.
# Needs a JDK 17 or later and the Android SDK at ANDROID_HOME; no device.
android-library:
    #!/usr/bin/env bash
    set -euo pipefail
    java_home="${JAVA_HOME:-$(/usr/libexec/java_home 2>/dev/null || true)}"
    [ -n "$java_home" ] || { echo "android-library: set JAVA_HOME to a JDK 17 or later" >&2; exit 1; }
    [ -n "${ANDROID_HOME:-}" ] || { echo "android-library: set ANDROID_HOME to the Android SDK" >&2; exit 1; }
    case "$(uname -s)" in Darwin) ext=dylib ;; *) ext=so ;; esac
    out="$PWD/target/kotlin"
    cargo build -p kouneli-ffi --locked
    rm -rf "$out/bindings"
    cargo run -p xtask --features bindgen --locked -- bindgen --config crates/kouneli-ffi/bindgen.toml \
        --library "target/debug/libkouneli_ffi.$ext" --out "$out/bindings"
    jni="$PWD/target/android/jniLibs"
    cd android
    JAVA_HOME="$java_home" ./gradlew --console=plain :kouneli:testDebugUnitTest :kouneli:lintRelease :kouneli:assembleRelease \
        -Pkouneli.bindings="$out/bindings" -Pkouneli.jniLibs="$jni"

# The interop rig app (android/rig, ADR 0010), with the native libraries,
# installed on each adb serial given, with its Bluetooth permissions granted.
# Builds the libraries first (`just android`), so needs the NDK, as well as a
# JDK and the Android SDK.
android-rig +serials:
    #!/usr/bin/env bash
    set -euo pipefail
    java_home="${JAVA_HOME:-$(/usr/libexec/java_home 2>/dev/null || true)}"
    [ -n "$java_home" ] || { echo "android-rig: set JAVA_HOME to a JDK 17 or later" >&2; exit 1; }
    [ -n "${ANDROID_HOME:-}" ] || { echo "android-rig: set ANDROID_HOME to the Android SDK" >&2; exit 1; }
    just android
    built="$PWD/target/android"
    (cd android && JAVA_HOME="$java_home" ./gradlew --console=plain :rig:assembleDebug \
        -Pkouneli.bindings="$built/kotlin" -Pkouneli.jniLibs="$built/jniLibs")
    for serial in {{ serials }}; do
        adb -s "$serial" install -r android/rig/build/outputs/apk/debug/rig-debug.apk
        for permission in BLUETOOTH_SCAN BLUETOOTH_CONNECT BLUETOOTH_ADVERTISE ACCESS_FINE_LOCATION; do
            adb -s "$serial" shell pm grant kouneli.rig "android.permission.$permission" 2>/dev/null || true
        done
    done

# The Phase 1 interop suite with Kouneli on an Android device (ADR 0010): the
# rig app on `serial`, the pinned reference on this machine's 127.0.0.1. UDP
# needs an emulator. Tests run one at a time, against one rig.
interop-android serial python="python3.12": (android-rig serial)
    #!/bin/sh
    set -eu
    python="$(sh interop/setup.sh {{python}})"
    KOUNELI_INTEROP_PYTHON="$python" KOUNELI_INTEROP_ANDROID={{ quote(serial) }} tools/testing/heavy.sh \
        cargo test -p kounelid --test 'interop*' --locked -- --ignored --test-threads 1

# Kouneli to Kouneli over Bluetooth LE between two phones (D71, ADR 0010), with the
# rig app on both. Needs Bluetooth on and the phones near each other.
interop-ble a b: (android-rig a b)
    KOUNELI_INTEROP_BLE="{{ a }} {{ b }}" cargo test -p kounelid --test ble_phones --locked -- --ignored

# Clippy on `kouneli-ffi` and everything under it for each Android target, so
# code that only Android compiles is linted too (ADR 0006). Needs only the
# targets' standard libraries, which rustup adds once; no NDK or device.
android-check:
    #!/usr/bin/env bash
    set -euo pipefail
    for target in {{ android_targets }}; do
        rustup target add "$target" >/dev/null
        cargo clippy -p kouneli-ffi --target "$target" --locked -- -D warnings
    done

# Clippy on the browser node and the engine for WebAssembly (ADR 0014),
# tests included. Needs only the target's standard library, which
# rust-toolchain.toml names.
wasm-check:
    cargo clippy -p kouneli-core -p kouneli-node --target wasm32-unknown-unknown --locked -- -D warnings
    cargo clippy -p kouneli-wasm --all-targets --target wasm32-unknown-unknown --locked -- -D warnings
    cargo clippy -p kouneli-wasm --all-targets --all-features --target wasm32-unknown-unknown --locked -- -D warnings
    cargo clippy -p kouneli-js --target wasm32-unknown-unknown --locked -- -D warnings
    cargo clippy -p kouneli-js --all-targets --all-features --target wasm32-unknown-unknown --locked -- -D warnings
    cargo clippy -p kouneli-vectors --all-targets --target wasm32-unknown-unknown --locked -- -D warnings

# The browser node's tests in WebAssembly, under Node (D139). Needs Node 22
# or later, and wasm-bindgen-test-runner at the lockfile's wasm-bindgen
# version: `cargo install wasm-bindgen-cli --version <it> --locked`.
wasm-test:
    #!/usr/bin/env bash
    set -euo pipefail
    node_major="$(node --version 2>/dev/null | sed -E 's/^v([0-9]+).*/\1/' || true)"
    [ "${node_major:-0}" -ge 22 ] 2>/dev/null || { echo "wasm-test: needs Node 22 or later, for its WebSocket; found '${node_major:-none}'" >&2; exit 1; }
    want="$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/"/, "", $3); print $3}' Cargo.lock)"
    have="$(wasm-bindgen-test-runner --version 2>/dev/null | awk '{print $2}' || true)"
    [ "$have" = "$want" ] || { echo "wasm-test: needs wasm-bindgen-test-runner $want, found '${have:-none}': cargo install wasm-bindgen-cli --version $want --locked" >&2; exit 1; }
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
        cargo test -p kouneli-wasm --target wasm32-unknown-unknown --locked

# The JavaScript bindings' tests (D140): builds kouneli-js for WebAssembly
# with its test pipe, writes its JavaScript with wasm-bindgen for Node, and
# runs crates/kouneli-js/tests under Node's own test runner. Needs what
# wasm-test needs; wasm-bindgen comes with wasm-bindgen-cli.
js-test:
    #!/usr/bin/env bash
    set -euo pipefail
    node_major="$(node --version 2>/dev/null | sed -E 's/^v([0-9]+).*/\1/' || true)"
    [ "${node_major:-0}" -ge 22 ] 2>/dev/null || { echo "js-test: needs Node 22 or later; found '${node_major:-none}'" >&2; exit 1; }
    want="$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/"/, "", $3); print $3}' Cargo.lock)"
    have="$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)"
    [ "$have" = "$want" ] || { echo "js-test: needs wasm-bindgen $want, found '${have:-none}': cargo install wasm-bindgen-cli --version $want --locked" >&2; exit 1; }
    # The build's own target directory, and no older build left in it to test.
    target="$(cargo metadata --format-version 1 --no-deps --locked | sed -E 's/.*"target_directory":"([^"]*)".*/\1/')"
    wasm="$target/wasm32-unknown-unknown/debug/kouneli_js.wasm"
    rm -f "$wasm"
    cargo build -p kouneli-js --features pipe --target wasm32-unknown-unknown --locked
    out="$(mktemp -d)"
    trap 'rm -rf "$out"' EXIT
    wasm-bindgen --target nodejs --out-dir "$out" "$wasm"
    KOUNELI_JS="$out/kouneli_js.js" node --test --test-timeout=120000 crates/kouneli-js/tests/*.test.mjs

# Kept identities in headless Chrome (D141): kouneli-wasm's `browser` test,
# with IndexedDB and Web Locks, which Node lacks. Needs what wasm-test needs,
# Chrome, and the chromedriver for it on the PATH or in CHROMEDRIVER.
browser-test:
    #!/usr/bin/env bash
    set -euo pipefail
    want="$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/"/, "", $3); print $3}' Cargo.lock)"
    have="$(wasm-bindgen-test-runner --version 2>/dev/null | awk '{print $2}' || true)"
    [ "$have" = "$want" ] || { echo "browser-test: needs wasm-bindgen-test-runner $want, found '${have:-none}': cargo install wasm-bindgen-cli --version $want --locked" >&2; exit 1; }
    driver="${CHROMEDRIVER:-$(command -v chromedriver || true)}"
    [ -n "$driver" ] && [ -x "$driver" ] || { echo "browser-test: needs chromedriver for your Chrome, on the PATH or in CHROMEDRIVER" >&2; exit 1; }
    # The runner tries other browsers' drivers before Chrome's: none of them.
    log="$(mktemp)"
    trap 'rm -f "$log"' EXIT
    env -u GECKODRIVER -u SAFARIDRIVER -u MSEDGEDRIVER -u GECKODRIVER_REMOTE -u SAFARIDRIVER_REMOTE \
        -u CHROMEDRIVER_REMOTE -u MSEDGEDRIVER_REMOTE \
        CHROMEDRIVER="$driver" CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
        cargo test -p kouneli-wasm --features pipe --test browser --target wasm32-unknown-unknown --locked 2>&1 | tee "$log"
    grep -q 'Running headless tests in Chrome' "$log" || { echo "browser-test: the tests didn't run in Chrome" >&2; exit 1; }
    grep -Eq 'test result: ok\. [1-9][0-9]* passed' "$log" || { echo "browser-test: no test passed" >&2; exit 1; }

# The API vectors in headless Chrome (D142): each case's nodes are browser
# nodes joined through a real `kounelid` gateway, started afresh for each
# vector file, within its shared budgets (D117). Needs what browser-test needs.
vectors-browser-test:
    #!/usr/bin/env bash
    set -euo pipefail
    want="$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/"/, "", $3); print $3}' Cargo.lock)"
    have="$(wasm-bindgen-test-runner --version 2>/dev/null | awk '{print $2}' || true)"
    [ "$have" = "$want" ] || { echo "vectors-browser-test: needs wasm-bindgen-test-runner $want, found '${have:-none}': cargo install wasm-bindgen-cli --version $want --locked" >&2; exit 1; }
    driver="${CHROMEDRIVER:-$(command -v chromedriver || true)}"
    [ -n "$driver" ] && [ -x "$driver" ] || { echo "vectors-browser-test: needs chromedriver for your Chrome, on the PATH or in CHROMEDRIVER" >&2; exit 1; }
    cargo build -p kounelid --locked
    target="$(cargo metadata --format-version 1 --no-deps --locked | sed -E 's/.*"target_directory":"([^"]*)".*/\1/')"
    port="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
    work="$(mktemp -d)"
    pid=""
    gateway_log=""
    # On failure, the gateway's log; then stop it and clean up.
    trap 'status=$?; [ "$status" -ne 0 ] && [ -n "$gateway_log" ] && cat "$gateway_log" >&2; [ -n "$pid" ] && kill "$pid" 2>/dev/null; rm -rf "$work"' EXIT
    # The test reads the gateway's URL at build time.
    export KOUNELI_GATEWAY="ws://127.0.0.1:$port"
    # The runner tries other browsers' drivers before Chrome's: none of them.
    run_test() {
        env -u GECKODRIVER -u SAFARIDRIVER -u MSEDGEDRIVER -u GECKODRIVER_REMOTE -u SAFARIDRIVER_REMOTE \
            -u CHROMEDRIVER_REMOTE -u MSEDGEDRIVER_REMOTE \
            CHROMEDRIVER="$driver" CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
            WASM_BINDGEN_TEST_TIMEOUT=300 \
            cargo test -p kouneli-vectors --test browser --target wasm32-unknown-unknown --locked -- "$1" 2>&1 | tee "$work/log"
        grep -q 'Running headless tests in Chrome' "$work/log" || { echo "vectors-browser-test: $1 didn't run in Chrome" >&2; exit 1; }
        grep -Eq 'test result: ok\. 1 passed' "$work/log" || { echo "vectors-browser-test: $1 didn't pass" >&2; exit 1; }
    }
    run_test every_file_has_a_test
    i=0
    for file in spec/vectors/api/*.toml; do
        name="$(basename "$file" .toml | tr - _)"
        # Short paths: the control socket's must fit in 104 bytes.
        i=$((i + 1))
        data="$work/d$i"
        gateway_log="$work/d$i.log"
        mkdir -m 700 "$data"
        "$target/debug/kounelid" run --data "$data" --transport --gateway "127.0.0.1:$port" > "$gateway_log" 2>&1 &
        pid=$!
        ready=""
        for _ in $(seq 100); do
            if grep -q 'browser gateway on' "$gateway_log"; then ready=1; break; fi
            kill -0 "$pid" 2>/dev/null || { echo "vectors-browser-test: kounelid stopped before its gateway opened" >&2; exit 1; }
            sleep 0.1
        done
        [ -n "$ready" ] || { echo "vectors-browser-test: kounelid's gateway didn't open within 10 s" >&2; exit 1; }
        run_test "api_2_browser_nodes_pass_$name"
        kill "$pid" 2>/dev/null || { echo "vectors-browser-test: kounelid stopped during $name" >&2; exit 1; }
        wait "$pid" 2>/dev/null || true
        pid=""
    done

# Builds `kouneli-ffi` for each Android target and writes its Kotlin, into
# target/android: jniLibs/<abi>/libkouneli_ffi.so for an Android library, and
# kotlin/ (ADR 0006, Phase 2 item 7). Needs the Android NDK at
# ANDROID_NDK_HOME, but no device. `api` is the lowest Android API level the
# libraries run on.
android api="24":
    #!/usr/bin/env bash
    set -euo pipefail
    api={{ quote(api) }}
    case "$api" in ''|*[!0-9]*) echo "android: api must be a number, not '$api'" >&2; exit 1 ;; esac
    ndk="${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME to the Android NDK}"
    case "$(uname -s)" in
        Darwin) host=darwin-x86_64 ;;
        Linux) host=linux-x86_64 ;;
        *) echo "android: no NDK toolchain for $(uname -s)" >&2; exit 1 ;;
    esac
    bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
    out=target/android
    rm -rf "$out"
    for target in {{ android_targets }}; do
        case "$target" in
            aarch64-linux-android) clang=aarch64-linux-android abi=arm64-v8a ;;
            armv7-linux-androideabi) clang=armv7a-linux-androideabi abi=armeabi-v7a ;;
            x86_64-linux-android) clang=x86_64-linux-android abi=x86_64 ;;
        esac
        linker="$bin/$clang$api-clang"
        [ -x "$linker" ] || { echo "android: no $linker; is the NDK at $ndk?" >&2; exit 1; }
        rustup target add "$target" >/dev/null
        upper="$(echo "$target" | tr 'a-z-' 'A-Z_')"
        lower="${target//-/_}"
        env "CARGO_TARGET_${upper}_LINKER=$linker" "CC_$lower=$linker" "AR_$lower=$bin/llvm-ar" \
            cargo build -p kouneli-ffi --release --locked --target "$target"
        mkdir -p "$out/jniLibs/$abi"
        cp "target/$target/release/libkouneli_ffi.so" "$out/jniLibs/$abi/"
    done
    cargo run -p xtask --features bindgen --locked -- bindgen --config crates/kouneli-ffi/bindgen.toml \
        --library target/aarch64-linux-android/release/libkouneli_ffi.so --out "$out/kotlin"
    echo "android: libraries in $out/jniLibs, Kotlin in $out/kotlin"
