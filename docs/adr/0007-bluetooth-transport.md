# ADR 0007: Bluetooth LE in Kotlin, frames in Rust

Status: accepted (2026-11-20), with ADR 0006, which this builds on. The human chose Kotlin for Bluetooth on 2026-11-19.

## Context

Phase 2's Bluetooth is BLE phone to phone, between Kouneli nodes (D71). How Bluetooth reaches Rust had two options (Phase 2 item 3):

- **A Rust BLE crate.**
  - On Android every such crate calls Android's own Bluetooth API through JNI, so it adds a layer and a mixed Rust/Java build without being more robust.
  - Phone to phone needs one side to advertise and serve (the peripheral role). btleplug, the established crate, only connects out.
  - The one crate found that does both roles on Android, blew, was alpha in November 2026 and still needs Kotlin glue.
- **Kotlin does Bluetooth, and Rust gets the bytes.** Android's API is used directly, nothing joins the Rust dependency tree, and the transport fits the interface model `kouneli-iface` already has: bounded queues, counters and strict framing (D27, D28). The cost is a second BLE implementation for iOS in Phase 4, in Swift, against the same boundary.

The human chose the second.

## Decision

1. **Kotlin owns the radio side:**
   - advertising, scanning, the GATT server and client, connections and their lifetimes;
   - Android's Bluetooth permissions;
   - whatever foreground service the app needs to keep running.

   It moves opaque bytes and parses nothing.
2. **Rust owns everything about the bytes.** Each BLE connection is a stream of bytes. Rust frames packets on it with the HDLC framing TCP uses (D27), and decodes with the same strict, bounded, fuzzed decoder. Parsing untrusted input stays in Rust, where §15's fuzzing covers it.
3. **The boundary is a pull API on `kouneli-ffi`, with no callbacks** (ADR 0006 rule 7). `KouneliNode.openBluetooth()` returns an `KouneliBluetoothLink` object for one connection:
   - **`push(bytes)`:** a chunk the peer sent, decoded at once, so Kotlin never buffers for Rust. A frame that finds the inbound queue full is dropped and counted, as on TCP. A chunk over 512 bytes is refused.
   - **`pull()`:** suspends until there is a chunk to write, of at most the chunk size Kotlin set. It returns `null` once the link is closed.
   - **`setChunkSize(n)`:** the connection's ATT MTU less 3, once negotiated.
   - **`disconnect()`:** from either side. Rust closes the interface; Kotlin drops the connection. (Not `close()`, which UniFFI's Kotlin gives every object to release it.)
4. **One connection is one interface,** point to point, like a TCP connection (D28). The interface is a new `InterfaceKind::Bluetooth`:
   - not a shared medium (D21);
   - it may carry encryption, since no amateur rule applies (CRYPTO-1);
   - its packet size is the usual MTU, since framing spans chunks;
   - its announce-budget bitrate is 100 kbit/s (*provisional*) until item 8 measures it.
5. **The transport is GATT, one service with two characteristics.**
   - The service is identified by a fixed 128-bit UUID for Kouneli: `334cd56b-0055-4765-a2d5-a2273dcf669f`. The connecting side writes to `9b6b0786-5d06-49e1-bfbf-7f33e6e4f13d`, and the serving side notifies on `9f713f9a-0456-434f-b1fd-71264681fd50` (`android/kouneli`'s `KouneliGatt`).
   - The connecting side writes on one characteristic, without response; the serving side notifies on the other.
   - Both sides ask for an ATT MTU of 517.
   - GATT works on every Android device that does BLE. L2CAP connection-oriented channels give a plain stream and more throughput, but vendor support is uneven; they may come later behind the same boundary.
6. **Every phone both advertises and scans.** Two phones may end up with a connection each way, which is two interfaces to the same peer. Kouneli's duplicate suppression (D8) handles the doubled packets, and Kotlin may drop one connection later.
7. **There is no Bluetooth pairing or bonding.** Kouneli's links encrypt and authenticate end to end (§9), and pairing prompts don't suit a mesh.
   - BLE peers are untrusted, like accepted TCP connections (D28): at most 8 connections at once (*provisional*).
   - A connection that delivers no valid frame for 600 seconds is closed.
   - The per-interface inbound budget (D30) applies.
8. **Advertisements carry the service UUID and nothing else.** No identity hash and no destination; those travel in announces, once connected. Android randomises the BLE address. The advertisement does still show that a phone runs Kouneli.

## Consequences

- **`kouneli-iface`** gains `InterfaceKind::Bluetooth` and a driver that turns pushed chunks into packets and packets into chunks, over the existing HDLC framing. The chunking path gets a fuzz target. No Bluetooth crate joins the dependency tree.
- **`kouneli-ffi`** gains `BluetoothLink` (ADR 0006).
- **Kotlin code lives in this repository** as an Android library: the generated bindings and the BLE transport. It's built by its own recipe, not by `just check`. Its dependencies are the Android SDK and Kotlin coroutines (Apache-2.0); they need the human's approval like Rust crates, recorded beside the cargo-deny policy.
- **iOS in Phase 4** implements the same service and the same push and pull boundary in Swift with CoreBluetooth. The Rust side is shared.
- **Spec §7** already lists Bluetooth LE phone to phone for Phase 2, so this ADR needs no spec change.

## Not verified

- Throughput, latency and loss of GATT between real phones, and how many connections a phone keeps up at once. Item 8 measures them on devices.
- That Android delivers write-without-response chunks in order without dropping them under load. A lost chunk loses one frame, which the decoder drops and counts, but sustained loss would need writes with response or L2CAP.
- Background limits: scanning and advertising with the screen off, and Android's scan throttling.
