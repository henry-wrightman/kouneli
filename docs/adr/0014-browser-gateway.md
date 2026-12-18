# ADR 0014: The browser gateway

Status: accepted (2026-11-21, the human), Phase 3 item 4 (D79). It takes effect with the human's spec §7 and §14 patch, with `kouneli-ffi`'s §3 row; the new crates' §3 rows land with the work that creates them. Its dependencies are item 6's.

## Context

**What the spec says.**
- §1, goal 6: Kouneli runs "in browsers (through a gateway), from one Rust core".
- §7: "Browser gateway (WebSocket), Phase 3: browsers can't open raw sockets."
- §14: browsers are clients through a WebSocket gateway.
- §12: "The API is identical in the real backends and the simulator."
- §2, principle 5: one implementation of each rule.
- §3 gives `kouneli-ffi` "UniFFI (Kotlin, Swift) and WASM bindings".
- D12: listeners bind only where configured; interface access codes wait for an internet-exposed deployment.

**What Ithrane plans.** A browser light client "served by zone boxes": Phase 3 in its §15 table, Phase 4 in its phase table. It verifies checkpoints and proofs itself, and its wallet signs with its own keys. Its `kz-client` is a Rust crate with a WebAssembly build, so it would use Kouneli from Rust, not only from JavaScript.

**What is in the way.**
- **Budgets** (spec §3, counting tests):
  - `kouneli-ffi` is at 987 of its 1,000 lines;
  - `kouneli-iface` at 6,373 of 6,500;
  - `kouneli-node` at 8,749 of 9,000.
- **The runtime.** `kouneli-node`, `kouneli-core` and the crates under them use no clock, thread or socket of their own. `kouneli-core` takes only Tokio's `sync`, which builds for `wasm32-unknown-unknown`. `kouneli-runner`, which drives the engine on Tokio's network and timers, can't.
- **Randomness.** `getrandom` 0.2 needs its `js` feature in a browser. Only `kouneli-crypto` may depend on `getrandom` (`check-arch`).
- **The reference has no WebSocket interface.** The link from browser to gateway is Kouneli's own; the packets on it are ordinary.
- **Interface limits.** The router admits 64 interfaces by default, and each TCP listener holds 16 connections.
- **Path requests.** A reference transport node in its default mode doesn't pass on a request for a destination it doesn't know (ADR 0013).

## Options

- **A. An Kouneli node in the browser.**
  - The browser runs `kouneli-node`'s engine, compiled to WebAssembly, behind the §12 API. Its one interface is a WebSocket to a gateway, an `kounelid` with a WebSocket listener.
  - The browser has its own identity, and messages are encrypted end to end, as they are everywhere else.
  - The API vectors (API-2) run there too.
  - Costs: a WebAssembly build, a browser driver, keys kept in browser storage, and new dependencies.
- **B. A thin client.** The gateway runs the node; the browser speaks a small remote-call protocol over the WebSocket to send and subscribe through it.
  - Small, with no keys in the browser.
  - But the gateway decrypts everything for its browsers, holds their identities or shares its own, and offers a second API that isn't §12 and must be secured on its own.
  - It doesn't meet goal 6's "one Rust core" or §12's identical API.

## Decision

1. **Option A.** A browser runs an Kouneli node; the gateway is a node that browsers connect to.
2. **Two new crates.** Their §3 rows land with the work that creates them, since `check-arch` fails on a §3 crate that isn't in the workspace:

   | Crate | Responsibility | May depend on | Budget |
   | --- | --- | --- | --- |
   | `kouneli-ws` | The gateway's WebSocket listener and connections, on Tokio | types, wire, iface | 1,500 |
   | `kouneli-wasm` | The browser node: the engine's driver on the page's event loop, its WebSocket, timers, keys and emission time in browser storage, and the §12 API for Rust and JavaScript | types, crypto, wire, core, node | 2,000 |

   - `kouneli-ffi` keeps UniFFI for Kotlin and Swift; §3 points the browser's bindings at their own crate.
   - `kouneli-iface` gains `InterfaceKind::WebSocket`: point to point, at IP speeds.
   - **One rule, one place** (§2 principle 5). `kouneli-wasm`'s driver is I/O glue, as `kouneli-runner`'s is. The rules both apply move into `kouneli-node` first, where both call them: the emission-time arithmetic (D58) and the driver's choice of what to send next.
3. **The wire between browser and gateway.**
   - Each WebSocket binary message carries one Kouneli packet, at most the MTU (500 bytes, §6). A packet with the access-code flag is refused, as on every interface.
   - The WebSocket library's frame and message limits are set to 500 bytes, so nothing larger is buffered.
   - A text message, a larger message or a fragmented one closes the connection.
4. **The gateway, in `kounelid` over `kouneli-ws`:**
   - **Binding.** The listener is off by default, and binds only where configured: 127.0.0.1 unless the operator says otherwise (D12). One gateway listener a node.
   - **TLS.** Kouneli doesn't do it. A page served over HTTPS needs `wss://`, which the box's web server or reverse proxy terminates in front of the listener. That keeps a TLS library and certificates out of Kouneli.
     - Behind a proxy every connection comes from 127.0.0.1, so the per-address limit TCP listeners have can't apply. The proxy limits per client if the operator wants it.
   - **Origins.** The WebSocket handshake's `Origin` must be one the operator lists, or a loopback origin when none is listed.
     - That stops other web pages from using a visitor's browser to reach the gateway.
     - It doesn't authenticate anyone: a program that isn't a browser can send any origin.
   - **Limits:**
     - 16 connections by default, as a TCP listener has, at most 32. That keeps the rest of the node's 64 interfaces for its peers and radios.
     - All gateway connections share one budget for signature checks and new paths, so a crowd of browsers can't take the node's.
     - Each connection also has the per-interface limits every interface has (§8, §13).
   - **Keeping connections open.**
     - The gateway sends a WebSocket ping every 30 s, under common proxies' 60 s read timeout, and the browser answers it unprompted.
     - A connection with no valid packet and no answer to a ping for 600 s is closed, as a TCP listener's are.
   - **Relaying.** A node with a gateway listener relays (D73): browsers reach the zone and the zone reaches them. Switching transport off closes the listener and its connections.
   - **Announces from browsers** are relayed onto the gateway's IP interfaces as any announce is (D21), so nodes beyond reference relays learn their paths. They aren't relayed onto radio interfaces (LoRa, Bluetooth): browsers come and go, and radio airtime is scarce.
     - A radio node reaches a browser by asking for its path, which Kouneli relays pass on (D46). Across a reference transport node in its default mode it can't, as ADR 0013 found.
     - This is a per-interface rule in `kouneli-route`, which goes to an adversarial review with the work.
     - The reference's access-point interface mode, which may do something like this, is to observe before the work.
   - **Access codes** (D12) don't fit browsers: a code in a public page is public. A gateway reachable from the internet relies on its connection cap, shared budgets and limits; its origin list protects visitors, not the gateway. The D12 decision records that.
5. **The browser node, in `kouneli-wasm`:**
   - **The engine** runs on the page's event loop.
     - The engine's clock comes from `performance.now()`, which only goes forward, as `kouneli-runner`'s does. `Date.now()` gives only the Unix time that emission times need (D58).
     - Timers come from `setTimeout`, and the WebSocket from the browser's own.
   - **Keys.** The application chooses:
     - an identity for this page load only, which needs nothing stored;
     - or one kept in the origin's IndexedDB, with the emission time beside it (§8).
   - **Kept keys need care:**
     - Each emission time is written with strict durability before the announce goes out, as §8 asks.
     - The page asks for persistent storage. Without it the browser may evict the keys (Safari after 7 days unused), and the node starts as a new identity.
     - Only one tab at a time runs a kept identity: it holds a Web Lock on it. Another tab waits, or runs a page-load identity. Two engines on one identity would break §8's increasing times.
     - Kept keys are readable by any script on the origin, unlike D10's file. A page that keeps them must keep its scripts its own (a content security policy). Ithrane's light client decides whether that is enough.
   - **Reconnecting.** On reconnecting, the node announces again. A browser that reconnects often meets the per-identity announce limit (one a minute, five at once), which is the limit doing its job.
   - **The API.** §12's, as a Rust `Network` for Rust code compiled to WebAssembly, such as Ithrane's `kz-client`, and through `wasm-bindgen` for JavaScript, with promises for `send` and `recv`. The bounds and drop rules are the same.
   - **No relaying.** A browser is an end node.

   *Amended by D140 (2026-12-17): the JavaScript bindings are a crate of their own, `kouneli-js`, beside `kouneli-wasm`; the API vectors run through `kounelid`'s gateway, since a browser node keeps one connection.*

6. **Dependencies** (item 6, each pinned to a major version, placed by `check-arch`, with the protected rule changes that needs):
   - **For the gateway:** a WebSocket library on Tokio (`tokio-tungstenite`), in `kouneli-ws`. That needs Tokio's network allowed there.
     - It brings SHA-1 for the handshake's accept key, which isn't protocol crypto and isn't in `kouneli-crypto`; its approval says so.
     - It brings `http`, `httparse` and `rand`. Item 6 picks a version whose `rand` doesn't add a second `getrandom` or `rand_core` that the deny policy refuses.
   - **For the browser:** `wasm-bindgen`, `wasm-bindgen-futures`, `js-sys` and `web-sys` in `kouneli-wasm`. `getrandom`'s `js` feature is turned on inside `kouneli-crypto`, for WebAssembly only, which puts `wasm-bindgen` under a crate that needs an adversarial review.

**Amended by D81 (2026-11-21):** no WebSocket library. Every `tungstenite` takes `rand` with an OS RNG, which the deny policy bans, so `kouneli-ws` writes the server side itself and needs only `sha1`, through `kouneli-crypto`.

## Consequences

- **A §7 and §14 patch now:** the gateway's rules in §7, the browser in §14, and `kouneli-ffi`'s row in §3 pointing the browser's bindings elsewhere.
- **A §3 patch later:** each new crate's row and budget, with the work that creates it.
- **D12 gains a note:** access codes don't fit browser gateways, which rely on caps, shared budgets and limits.
- **Work before the crates:** the emission-time arithmetic and the driver's sending choice move into `kouneli-node`, so `kouneli-runner` and `kouneli-wasm` share them.
- **Tests:**
  - the framing: a fuzz target and refusal of text, fragmented and oversized messages;
  - the gateway's origin check, connection cap, shared budgets, pings and idle close;
  - the listener closing when transport goes off;
  - browsers' announces relayed onto IP interfaces and not radio ones, while path requests for them are answered;
  - the Web Lock on a kept identity;
  - the API vectors (API-2) in a headless browser or a WebAssembly runtime;
  - an end-to-end test of a browser node reaching a node behind the gateway.
- **A `just` recipe** for the WebAssembly build, and a target in `rust-toolchain.toml` (protected).
- **Ithrane:** its browser client links `kouneli-wasm` from Rust. Nothing changes for it now.

## Not verified

- **The WebAssembly build** of the crypto crates and `kouneli-node`: their size, and that every dependency builds for `wasm32-unknown-unknown`. The read of the code found no blocker. *Checked 2026-12-17: `kouneli-core` and `kouneli-node` build and pass Clippy for `wasm32-unknown-unknown` once `getrandom`'s `js` feature is on, and use no clock, thread, socket or file of their own. Their size is still to measure, with `kouneli-wasm`.*
- **How reverse proxies pass WebSockets** and pings in the setups zone boxes will use.
- **The reference's access-point interface mode.**
- **Whether browsers keeping their keys is safe enough** for Ithrane's light client: Ithrane's call.
