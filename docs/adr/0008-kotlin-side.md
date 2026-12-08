# ADR 0008: The Kotlin side and its dependencies

Status: accepted (2026-11-20). The human approved it and the dependencies below, including JUnit's EPL-2.0 for tests only, on 2026-11-20. The human protected the paths in point 4 the same day.

## Context

ADR 0006 gives Android its bindings through UniFFI, and ADR 0007 puts the Bluetooth LE transport in Kotlin, in this repository, "built by its own recipe, not by `just check`". Its dependencies "need the human's approval like Rust crates, recorded beside the cargo-deny policy". Four Phase 2 items wait on that:

- **Item 7:** the API vectors (API-2) run through the generated Kotlin.
- **Item 8:** the Kotlin GATT transport over `KouneliBluetoothLink`.
- **Item 9:** the data directory a phone passes to `KouneliNode.start` (ADR 0009).
- **Item 11:** running the interop suite from an Android device or emulator.

What the Kotlin needs:

- **UniFFI's generated Kotlin** needs JNA 5.12 or later to call the library, and `kotlinx-coroutines-core` 1.6 or later for its suspending functions (UniFFI 0.32's Gradle guide).
- **An Android library** needs the Android Gradle plugin and the Android SDK.
- **Running the vectors** needs only a JVM, since JNA loads the host library (`libkouneli_ffi.dylib` or `.so`) as it loads Android's.

The host has neither a JDK nor the Android SDK today.

## Decision

1. **One Gradle build, in `android/`, with two modules:**
   - **`android/kouneli`, an Android library (AAR).** It holds the Kotlin that `cargo xtask bindgen` writes, which isn't committed, and the libraries `just android` builds. Items 8 and 9 add the Bluetooth transport and a `start(context, …)` helper (ADR 0009). It needs the Android SDK.
   - **`android/vectors`, a Kotlin/JVM module.** It runs `spec/vectors/api` through the generated Kotlin against the host library: API-2 through the bindings, where the platform allows. It needs only a JDK.
     - `cargo xtask` turns the vectors into JSON for it, since xtask already reads TOML and writes JSON.
     - The Kotlin reads that JSON with `kotlinx-serialization-json`.
2. **The approved list is the version catalog,** `android/gradle/libs.versions.toml`. Like `deny.toml`, each entry is pinned with a reason and the date the human approved it. Nothing outside the catalog may be declared. Proposed for approval:

   | Dependency | Version | Licence | Ships in the app? | Why |
   | --- | --- | --- | --- | --- |
   | Gradle (wrapper) | 9.9.2 | Apache-2.0 | No | The build |
   | Android Gradle plugin | 9.5.2 | Apache-2.0 | No | Builds the AAR; brings its own build-time tree |
   | Kotlin (compiler, Gradle plugin, `kotlin-stdlib`) | 2.4.21 | Apache-2.0 | `kotlin-stdlib` | The language |
   | `kotlinx-coroutines-core` (and `-android`) | 1.11.0 | Apache-2.0 | Yes | UniFFI's suspending functions |
   | JNA (`@aar` on Android, jar on the JVM) | 5.19.1 | Apache-2.0, chosen from its LGPL-2.1-or-later or Apache-2.0 dual licence | Yes | UniFFI's calls into Rust |
   | `kotlinx-serialization-json` | 1.13.0 | Apache-2.0 | No: tests only | Reads the vectors |
   | JUnit Jupiter and its platform launcher | 6.1.3 | **EPL-2.0** | No: tests only | Runs the vectors |

   **JUnit is EPL-2.0, a weak copyleft licence** that the cargo-deny policy wouldn't allow in shipped code. It runs only in tests and never ships, but the human approves that by name.

   The versions are the latest stable releases on 2026-11-20. Kotlin 2.5 and AGP 9.6 are still pre-release.

   *When item 7 built it:* the vectors needed less than approved. JSON is read as plain `JsonElement`s, so no serialization compiler plugin; JUnit's own assertions replace `kotlin-test`; and AGP waits for the Android library (items 8 and 9). kotlinx-serialization has its own version, 1.13.0, not Kotlin's. The Kotlin Gradle plugin brings a build-time tree of its own (`kotlin-compiler-embeddable`, `kotlin-build-tools-*` at 2.4.0 and 2.4.21, gson, `kotlinx-coroutines-core-jvm` 1.8.0 among them), all listed in the verification metadata and none shipped.

   *When items 8 and 9 built the Android library:* AGP 9.5.2 joined the catalog, with its build-time tree and Android lint's: 160 more components in the verification metadata, none shipped. `gradle.properties` stops AGP downloading SDK packages, which it otherwise does unasked (it installed Platform-Tools once before that). UniFFI's Kotlin uses JNA's cleaner on every platform (`crates/kouneli-ffi/bindgen.toml`), since its default, `java.lang.ref.Cleaner`, needs API 33, and its Android cleaner would need `androidx.annotation`. `just android-library` runs the library's unit tests and lint, and builds the AAR.
3. **The supply chain is locked like Cargo's:**
   - Repositories are Google's Maven and Maven Central only, for plugins too, with no Gradle Plugin Portal.
   - The wrapper pins its distribution's SHA-256.
   - Gradle's dependency verification (`android/gradle/verification-metadata.xml`) holds a SHA-256 for every artifact, in strict mode, and dependency locking pins the resolved graph.
   - A new or changed dependency fails the build until the human adds it.
4. **Protected paths grow** (a change to the agent guide and its hooks, which only the human makes): `android/gradle/`, `android/settings.gradle.kts`, `android/gradle.properties` and the wrapper scripts, like `deny.toml` and the root `Cargo.toml`.
5. **Recipes, not `just check`:**
   - **`just kotlin-check`:** builds the host library, writes its Kotlin, and runs the JVM vectors. It needs a JDK (17 or later).
   - **`just android`:** also builds the AAR when `ANDROID_HOME` is set.

   Neither joins `just check` until every machine that runs it has a JDK. That is the human's call.
6. **Kotlin stays a thin layer.** It parses nothing from the network, holds no keys (ADR 0006 point 6), and has no protocol logic. Bluetooth is the exception ADR 0007 makes: Kotlin owns the radio, and Rust still owns the bytes.

## Consequences

- **The host needs a JDK 17 or later,** and the Android SDK for the AAR. Installing them is the human's.
- **`KouneliOptions` gains each stream's inbound capacity,** since every vector case sets one. That is a change to `kouneli-ffi`, not to §12.
- **Ithrane doesn't use any of this.** On Android it links `kouneli-runner` in Rust (ADR 0006).
- **iOS (Phase 4)** gets the same treatment for Swift, with its own ADR.
- **The licence review** (before a public release) covers JNA's licence choice and the AAR's notices.

## Not verified

- That AGP 9.5.2 builds with Gradle 9.9.2 and Kotlin 2.4.21 as listed. Nothing has been built yet.
- The size of AGP's build-time tree, which verification metadata will list in full.
- That UniFFI 0.32's Kotlin compiles cleanly with Kotlin 2.4. Its guide's examples use older versions.
