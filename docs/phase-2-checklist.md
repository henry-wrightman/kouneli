# Phase 2 checklist

Goal (spec §16): Ami on Android, behind the same public API (spec §12); Bluetooth; priority classes that keep lower classes moving under load (§11). Android is a client, and a relay while charging (§14).

**Gate:** the Phase 1 interop suite passes on Android over TCP and UDP (COMPAT-1), Ami to Ami over Bluetooth LE phone to phone (D71), the PRIO-1 and PRIO-2 tests pass, and every invariant names a passing test (`--require-tests` on).

**Order:** the decisions first (items 1–5), because the bindings, Bluetooth and the Android keystore each need a dependency or a spec change only the human can make. Then the work items, which can run in parallel once their decision lands: priority classes (item 6) needs none.

## Decisions first (human, with an agent's proposal)

1. [x] **What "over Bluetooth" means for the gate.** *Decided (D71): the proposal below, with the human's §16 patch.* Spec §7 lists Bluetooth LE phone to phone for Phase 2, and the decision register deferred RNode over Bluetooth to Phase 2 with Android. The gate runs the *interop* suite over Bluetooth, which needs the reference to speak the same Bluetooth transport. RNode over Bluetooth is a radio, and D69 moved the radio to before Phase 3. Proposal: the gate's Bluetooth is phone to phone between Ami nodes, tested Ami to Ami, with interop against the reference staying on TCP and UDP from the phone; a spec §16 wording change makes that explicit.
2. [x] **How Android reaches the node: an ADR.** *Decided: UniFFI for Kotlin, over `ami-runner` (ADR 0006, proposed until the human's §3 patch and the UniFFI approvals land).* `ami-ffi` exists but is empty and depends only on `ami-core`. Running a node on a phone needs `ami-runner` (Tokio, ADR 0003) behind the bindings, which is a spec §3 change to `ami-ffi`'s dependencies (D11 noted it). Questions for the ADR:
   - UniFFI for Kotlin (Swift waits for iOS in Phase 4; WASM for the browser in Phase 3);
   - what crosses the boundary: the §12 `Network` API as it is, with `Inbound` and `SendReceipt` as async objects, or a narrower callback API;
   - where the Tokio runtime lives and who drives it;
   - how the app passes its data directory, keys and emission-time store (D10, D58).
3. [x] **How Bluetooth reaches Rust: an ADR.** *Decided: Kotlin does BLE and Rust frames the bytes, over GATT with TCP's HDLC framing (ADR 0007).* A Rust BLE crate per platform, or the Android app does Bluetooth in Kotlin and hands frames to Rust through an interface `ami-ffi` exposes, as `ami-iface` interfaces do today (bounded queues, D28). The second keeps Bluetooth stacks out of the dependency tree. Either way, the ADR fixes the framing (BLE's small packets need the HDLC-style framing TCP uses, D27, or their own), the MTU, whether the medium is shared, and pairing.
4. [x] **Dependency approvals** in `deny.toml`, each pinned to a major version with a reason, in the PR that first needs it: UniFFI and what it brings, and any Bluetooth or keystore crates the ADRs choose. The `check-arch` rule for third-party crates and features lands with the first of these (D69). *Done (D72): UniFFI's crates for `ami-ffi`, and its generator as `cargo xtask bindgen`, approved for xtask only; `check-arch` keeps Tokio's runtime, UniFFI, `nix` and the crypto crates in the crates the decisions name. No Bluetooth crate is needed (ADR 0007); keystore crates wait for item 9.*
5. [x] **Priority classes' reserved capacity: the share and its invariant.** *Decided (D70): `control` strict; the rest share each interface's sending by weight, 8, 4, 2, 1; a new PRIO-2.* §11 says higher classes go first *and keep reserved capacity under load*; today the queues are strict priority (D9), so `bulk` can starve. PRIO-1 says higher classes are never starved by lower ones, which strict priority already meets. The reserve needs a second property, that every class gets its share under sustained load, which is a new invariant (spec change) and a value for each class's share.

## Work (agent unless marked; one concern per PR)

6. [x] **Reserved capacity per class** (§11, D9, D70). *Done: the scheduler and PRIO-2 (PR 93), and `ami-sim`'s `class_shares` tests, where a link kept busy for 30 simulated seconds splits 8:4:2:1, over single packets and over a link, and `control` still goes next.* Each class keeps a share of the outbound queue and of each interface's sending, so `sync` and `bulk` move under sustained `consensus` load, without letting a lower class delay a higher one past its share. Simulator tests under load, alongside PRIO-1's. Kizuna's `sync` catch-up is the first user (D9's "revisit when").
7. [ ] **`ami-ffi` for Android** (items 2, 4). The bindings the ADR chooses, with the API vectors (API-2) run through them where the platform allows. Builds for the Android targets in `just check` or a separate recipe, without needing a device. *So far: `ami-runner`'s `NodeThread` (PR 98) and the bindings, `AmiNode` and the §12 objects, tested from Rust with no runtime; `cargo xtask bindgen` writes their Kotlin. `just android` builds the Android libraries and their Kotlin with the NDK, and `just check` lints `ami-ffi` for each Android target. Left: the API vectors through the Kotlin, which needs a JVM harness.*
8. [ ] **An Android interface for Bluetooth** (items 1, 3). Phone-to-phone frames into an `ami-iface`-style interface with bounded queues and counters, its framing fuzzed like every frame decoder (§15), and its MTU reported (§11 frame-sized messages). *So far, the Rust half: `InterfaceKind::Bluetooth` and its link in `ami-iface` (HDLC framing in GATT chunks, at most 8 links, closed after 600 s with no valid frame, a fuzz target for the chunking), `NodeThread::open_bluetooth`, and `AmiNode.openBluetooth()` returning an `AmiBluetoothLink`. Left: the Kotlin GATT transport (needs the Kotlin toolchain approved), and measuring it on phones.*
9. [ ] **Keys on Android** (D10). Keys kept with the Android keystore, or encrypted at rest under a key it holds; never leaving the device (§5). The data-directory rules of D10 still hold where the platform has them. *Decided (ADR 0009): the keys file stays as D10 keeps it, in the app's no-backup directory in credential-encrypted storage, so file-based encryption covers it at rest and backups leave it out; no Keystore, no key bytes in Kotlin.*
10. [x] **Relaying while charging** (§14). The app tells the node when it may relay; the node turns transport on and off without restarting, and stops relaying on battery. *Done (D73): `AmiNode.setRelaying` over `set_transport` in the engine, the node and its thread; switching off drops queued relays and forgets relayed links and proof paths.*
11. [ ] **The interop suite on Android** (human runs it; agent writes the tooling). The Phase 1 suite from an Android device or emulator against the pinned reference, over TCP and UDP from the phone, and Ami to Ami over Bluetooth (item 1). *Needs ADR 0008's Kotlin side (accepted; not built yet).*
12. [ ] **Wi-Fi HaLow and long-range Wi-Fi** (§7, validator backhaul for Kizuna zones). These carry IP, so the TCP and UDP drivers should serve. The work is measuring them on real links, and fixing what that shows, such as bitrates for the announce budget (D21) or UDP broadcast across the bridge.

## Carried from Phase 1, not gating Phase 2

- **The proof wait counts from the send, not transmission** (D61). Starting it when a frame leaves the queue keeps slow links from reading `Unconfirmed` for packets that arrived. *Done.*
- **Path choice across interfaces** (D65). Lets the node's own traffic avoid an interface that refuses encryption, and stops a path being pulled onto one. *Done (D74).*
- **A link's proofs and acknowledgements on its own interface only** (D63). *Done.*
- **Kizuna's next re-pin** measures proof traffic before choosing `prove_deliveries`; Ami's proof budgets (D62, D63) are what it will see.
- **Before Phase 3's field test** (D69): the radio on, real-radio measurements, the amateur policy and §7's regulation questions, keeping airtime across restarts (D64, D67), and the two relay behaviours still to observe (ADR 0004).
- **Before a public release:** the licence review (Phase 1 item 2), and Ami's own licence.
- **Deferred, unchanged:** transfers over links (D32; Kizuna needs no transfer API), producing stamps before the pin moves to `rns` 1.6.2, persistent path tables (D13), interface access codes before any internet-exposed deployment (D12).

## Decided

- **The radio waits for Phase 3** (D69). Nothing in Phase 2 turns a LoRa radio on; RNode over Bluetooth comes with the radio.
- **The public API doesn't change for Android.** The §12 contract is shared with Kizuna; the bindings present it, or a subset the ADR names, without changing it.
