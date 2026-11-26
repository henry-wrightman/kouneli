# ADR 0010: The interop suite on Android, through a rig app

Status: accepted (2026-11-20). The human went ahead with it, installing the NDK and an emulator. Bluetooth waits for two phones.

## Context

Phase 2's gate (spec §16, D71) asks for:
- the Phase 1 interop suite passing on Android over TCP and UDP (COMPAT-1);
- Kouneli to Kouneli over Bluetooth LE, phone to phone.

Checklist item 11 says the human runs it and an agent writes the tooling.

How the Phase 1 suite works:
- The tests (`crates/kounelid/tests/interop*.rs`) start `kounelid` and the reference's driver (`interop/reference_peer.py`), both on 127.0.0.1.
- They drive `kounelid` through its command line: `run` with `--listen`, `--connect`, `--udp` or `--prove-deliveries`, then `send`, `status` and `subscribe` against its control socket.
- They read what happened from both sides' output.
- The interop rig's rule: the reference reaches only 127.0.0.1, never the LAN.

What Android brings:
- **The node runs in an app,** through `kouneli-ffi` and `android/kouneli`, not as `kounelid`.
- **An emulator reaches the host's loopback** as 10.0.2.2. The host reaches the emulator's ports through `adb forward` (TCP) and `adb emu redir` (UDP).
- **A real phone reaches the host's loopback** over USB with `adb reverse`, for TCP only.
- **The emulator has no usable Bluetooth LE,** so phone to phone needs two real phones.

## Decision

1. **The same Phase 1 tests, with the Kouneli side swapped.** The rig's `Amid` becomes the one place that knows how the Kouneli side runs. An environment variable, `KOUNELI_INTEROP_ANDROID=<adb serial>`, switches it from a local `kounelid` to a node on that device, and the tests themselves don't change. A test that needs something only `kounelid` has is skipped there, with a reason in its output.
2. **A rig app, `android/rig`,** a debug-only Android application. It runs one `KouneliNode` with `android/kouneli`'s helpers, and answers `kounelid`'s verbs over a line-based control channel:
   - `run`, with the same options;
   - `send`, `status` and `subscribe`;
   - `restart`, which keeps the data directory and so the keys.

   The channel listens on the device's 127.0.0.1 only, and the host reaches it through `adb forward`. The app is never published, and nothing of it is in the AAR.
3. **Over TCP and UDP, on an emulator.**
   - The reference stays on the host's 127.0.0.1, as the rig's rule asks; the app reaches it as 10.0.2.2.
   - For the tests where the reference connects to Kouneli, `adb forward` maps a host port to the app's listener.
   - UDP crosses with `adb emu redir add udp:…` one way and 10.0.2.2 the other.

   An emulator is Android, so this is the gate's "on Android". A real phone over USB covers TCP the same way, through `adb reverse`; UDP from a phone would need the LAN, which the rig's rule forbids.
4. **Bluetooth LE, between two phones.** The rig app also starts `KouneliBluetooth`. A host test (`crates/kounelid/tests/ble_phones.rs`, run by `just interop-ble SERIAL_A SERIAL_B`) starts a Bluetooth-only node on each phone and checks that a message crosses each way. There's no reference in this part: D71 tests it Kouneli to Kouneli.
5. **No new libraries.** The rig app uses `android/kouneli`, AGP's application plugin (the same AGP artifact, approved by ADR 0008; only its marker artifact joins the verification metadata) and the platform. AndroidX Test isn't needed, because the tests stay in Rust on the host.
6. **Recipes** (a protected change):
   - `just interop-android [serial]`: builds the native libraries (`just android`, which needs the NDK), builds and installs the rig app, and runs the Phase 1 suite against it.
   - `just interop-ble A B`: the Bluetooth part.

## Consequences

- **The rig's `Amid` gains an Android backend** that drives `adb`: install, start, forward ports, and talk to the control channel. That's test code in `kounelid`'s crate, within its budget.
- **The human installs:**
  - the NDK (`sdkmanager "ndk;…"`, with `ANDROID_NDK_HOME`);
  - the emulator and a system image (`sdkmanager "emulator" "system-images;android-36;google_apis;arm64-v8a"`, then an AVD);
  - for Bluetooth, two phones with USB debugging on.
- **The human runs both recipes** and records the results in the checklist, as item 11 says.
- **Without the gate's runs, Phase 2 can't close.** This ADR only makes them possible.

## As built

- **The rig app** (`android/rig`): `RigActivity` keeps the screen on and opens the control channel on port 7171. `ControlServer` gives each connection a `Session`, one node with its own private directory, until the connection closes. A connection that starts with `subscribe` streams a session's messages as hex.
- **The rig's `Amid`** (`crates/kounelid/tests/rig/kounelid.rs`) holds a local `kounelid` or an Android session (`rig/android.rs`), with the same methods. The Android session formats messages exactly as `kounelid subscribe` prints them.
- **The bindings' status gains `links` and `deliveries_proven`**, for the tests that read `kounelid status`.
- **The native libraries:** `just android` built them for arm64, armv7 and x86_64 with NDK r28c, and generated the Kotlin from the arm64 library. The AAR and the rig app carry them.
- **The keys file on Android.** Android refuses hard links in an app's data directory, which D10's creation used. Creation now takes an exclusive `flock` on `keys.lock` through `nix` (std's `File::lock` isn't built for Android), looks for keys again under it, and renames `keys.new` into place. The human approved `nix` in `kouneli-runner`, with `fs` only.

## First run

On an emulator (Android 36, arm64, 2026-11-20), the Phase 1 suite against the pinned reference:

| File | Passed | Notes |
| --- | --- | --- |
| `interop.rs` | 11 of 11 | TCP both ways |
| `interop_costs.rs` | 2 of 3 | `compat_1_kouneli_takes_a_stamped_announce` failed: no path within 60 s |
| `interop_frames.rs` | 2 of 2 | through the frame proxy and `adb forward` |
| `interop_transport.rs` | 3 of 3 | two nodes on the device, a reference transport node on the host |
| `interop_udp.rs` | 5 of 5 | `adb emu redir` one way, 10.0.2.2 the other |

The stamped-announce test wasn't an Android failure. The reference holds each stamped announce until it has made the stamp's proof of work, which at its default value takes about a minute on one core on average, often more. The interop driver now asks for cheap stamps (ADR 0004, 2026-11-20), and the test passes in seconds, on the emulator as on the host. A second full run on the emulator, with the final keys code, passed all 24.

## Not verified

- **A real phone.** Only the emulator has run the suite.
- **Bluetooth LE between phones at all.** This is the first time `KouneliBluetooth` meets a radio.
