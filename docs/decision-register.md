# Decision register

This register records the technical decisions taken to reach a working MVP, and what is deferred past it. The agent recommended each one on 2026-11-14, at the human's request, balancing security, reliability and scale. None of them has been reviewed yet.

Each entry says what was chosen, why, and when to revisit it. A decision that needs spec text goes into a spec patch for the human. Once the human applies it, the spec is authoritative and the entry here only records why.

## The MVP

Two or more `kounelid` nodes on Linux exchange announces, single packets, links and chunked transfers with each other and with the pinned reference Reticulum, over TCP and UDP. Ithrane validators on one machine finalize transfers through Kouneli (Ithrane's milestone M2).

The MVP covers Phase 1 checklist items 4–14 without RNode. RNode and the real-radio measurements come straight after it, and Phase 1 still needs them to pass its gate.

## Decisions

### D1. Async runtime

Tokio, kept to the edges: its runtime runs only in `kouneli-iface` and `kounelid`, and `kouneli-core` uses only its `sync` primitives. The full reasoning is in ADR 0003.

### D2. Crypto libraries

- **Choice:** RustCrypto and dalek crates, all from one release generation (since D145, a newer one than D35's):
  - `x25519-dalek` and `ed25519-dalek`
  - `aes` with `cbc`, `hmac`, `hkdf` and `sha2`
  - `getrandom`, for the operating system's random number generator. The curve crates use `rand_core` for traits only, with no operating system generator.
  - `zeroize` for secrets
  - `subtle` for constant-time comparison
- **Use:** only inside `kouneli-crypto` (spec §9).
- **Token handling:** the MAC is checked in constant time before any decryption or padding check. Failure returns a single error with no detail, so the code never acts as a padding oracle.
- **Why:** these crates are widely reviewed and used, and come with no C toolchain or `unsafe` of our own. Using one generation keeps `multiple-versions = "deny"` passing.
- **Revisit when:** a crate has a security advisory, or the external review in Phase 4 asks for a change.

### D3. Ed25519 verification is strict

- **Choice:** announce and proof signatures are checked with strict verification. On top of the plain check, it rejects weak (small-order) public keys and signature points, and non-canonical point encodings.
- **Why:** honest peers never produce those. Accepting them allows signatures that several keys or messages satisfy, and verifiers that disagree about validity.
- **Revisit when:** the interop suite shows the reference producing signatures that strict verification rejects.

### D4. Other dependencies

| Crate | Where | Why |
| --- | --- | --- |
| `bytes` 1.x | `kouneli-core` and up | The §12 API uses `Bytes`. Spec §3 lets `kouneli-types` depend on nothing, so the §12 types that carry payloads live in `kouneli-core` (D5). |
| `tokio` 1.x | Runtime in `kouneli-iface` and `kounelid`; `sync` only in `kouneli-core` | D1 |
| `serialport` | `kouneli-iface`, behind a feature | RNode over USB. Default features stay off, so release builds don't link the system udev library, and ports are named in the configuration. `deny.toml` checks all features, so the udev crates still need approval. |
| `toml` with `serde` | `kounelid` configuration; dev-dependency of `kouneli-core` for the vector runner | Both are approved today with reasons that start "xtask only", and `check-release-deps` fails any shipped crate that reaches them. Shipping them in `kounelid` means the human rewrites those reasons in `deny.toml`. The dev-dependency needs no change. |
| `tracing` | `kouneli-core`, `kouneli-iface`, `kounelid`; `tracing-subscriber` with default features off (plain-text output only) in `kounelid` | Structured logs for operating relays. |
| `proptest` | Dev-dependency only, if it passes `multiple-versions = "deny"` | The round-trip property tests that spec §6 requires. If it brings duplicate `rand` or `getrandom` versions, each fuzz target asserts the round trip instead, and unit tests replay its saved inputs. Not added so far: `kouneli-wire` uses fuzz targets plus seeded generators in its tests. |
| `libfuzzer-sys` 0.4 | Fuzz crates only (`crates/<crate>/fuzz`), each its own workspace that never ships | Fuzz targets for every parser (spec §6, §15). It brings `arbitrary`, `cc`, `jobserver`, `libc`, `shlex` and `find-msvc-tools`. libFuzzer itself is NCSA-licensed. Approved by the human on 2026-11-14. Fuzz workspaces sit outside the root cargo-deny graph. |

- **Not requested:** a command-line parser crate. `kounelid` has few flags, so it parses its arguments with the standard library.
- **Approval:** merging this register approves these crates in principle. Each crate's first PR carries the `deny.toml` and root `Cargo.toml` patch for the human to apply. That patch lists every transitive crate with a major-version pin and a reason.

### D5. `Inbound` methods (spec §12 patch)

- **Choice:** `Inbound` gets:
  - `try_recv`, which never waits
  - `async fn recv`, which works on any executor. After the node closes, it still returns the messages already queued, then `None`.
  - the number of queued messages and the number of dropped messages
- **Where:** `Inbound` and the message type it yields live in `kouneli-core`, which may use Tokio's `sync` primitives to wake `recv` (D1). `kouneli-types` keeps the plain types: hashes, destinations, priority classes, limits, `SendError` and receipts.
- **Why:** these match Ithrane's placeholder, which already has `try_recv` and the counters, and they force no runtime on applications (D1).
- **Revisit when:** an application needs a `Stream`. One can be added later without breaking these methods.

### D6. Group delivery before Phase 3 (spec §12 patch)

- **Choice:** `SendError` gains an `Unsupported` variant, meaning this node doesn't offer the operation. Until group delivery (§11) lands in Phase 3, `send_group` returns it. Ithrane's `kz-net` sends to each committee member with `send` and handles each member's result on its own.
- **Why:**
  - `NoPath` would read as "retry after path discovery", and an application would retry forever.
  - `SendError` is `#[non_exhaustive]`, so a new variant breaks no caller.
  - This needs no API for group membership, which §12 doesn't define yet.
  - For a committee of 4 to about 20 validators over TCP and UDP, sending to each member costs little.
- **Ithrane:** its spec §14 says validator traffic uses group delivery, so Ithrane needs a matching note until Phase 3.
- **Revisit when:** Phase 3 starts, or Ithrane runs over LoRa. There, sending one copy per member multiplies the airtime used.
- **Superseded by D76 (ADR 0011)** once its §12 patch lands: `send_group` delivers, one copy per member at first.

### D7. Facts the spec marks *verify*

ADR 0004 confirms the 500-byte limit, the token format and the verification of relayed link proofs, and its spec patch removes those markers.

- **Choice:** until the interop rig confirms the rest, Kouneli implements the spec text as written, taking the stricter reading wherever one exists:
  - relayed link proofs are verified
  - older announcements are dropped
  - packets are limited to 500 bytes
  - content uses the token format in §9
  - a packet's payload is at most 465 bytes, so a relay can always add a transport ID
  - a packet has a transport ID exactly when its propagation is transport
  - announces and link requests go only to single destinations
- **Why:** the strict reading fails closed (spec §2).
- **Revisit when:** if the strict reading breaks interop with honest peers, an ADR and a spec patch follow.

### D8. Limits

Every limit is a named constant in `kouneli-types`. `kounelid` may lower one but never raise it above the hard cap. These are the starting values, all *provisional*:

| Table or queue | Value |
| --- | --- |
| Path table | 16,384 entries |
| Known identities | 16,384 entries |
| Announce cache | 16,384 entries |
| Seen packet hashes (duplicate suppression) | 65,536, oldest evicted first |
| Pending path requests | 1,024 |
| Link table | 1,024 links |
| Announce rate-limit state, per identity | 16,384 entries, least recently used evicted first |
| Interfaces with admission state | 256 |
| Relayed announces queued per interface | 64, oldest kept, stale after ten minutes |
| Outbound queue | 256 messages per priority class |
| Inbound stream | 256 messages per stream by default, at most 8 MiB across all streams |
| Incoming chunked transfers | 4 per peer and 128 in all (32 before D146); each at most 8 MiB, at most 8 MiB per peer and 32 MiB in all (D26) |
| Announce bandwidth | The §8 cap, 2% per interface |

- **Chunked transfers:** a transfer states its total size before any data arrives. One that would pass a cap is refused before anything is allocated, and one that stalls is dropped after a timeout. Reassembly buffers are the most likely target for exhausting memory.
- **Why:** these values fit a Raspberry Pi relay with memory to spare, and every table that RES-1 covers stays bounded (spec §2).
- **Revisit when:** field measurements or the simulator show eviction under normal load.

### D9. Outbound priority

- **Choice:** strict priority across the per-class queues. A full queue returns `QueueFull { class }`. This satisfies PRIO-1: a lower class never delays a higher one.
- **Deferred to Phase 2:** the capacity that §11 reserves for each class, which keeps lower classes moving under load. *Decided by D70: weighted shares, `control` strict.*
- **Untrusted peers:** the class on an incoming packet is whatever the sender claimed, so a peer could flood `control` to starve everyone else. The per-identity and per-interface rate limits (§13) apply before a packet is queued, so one peer can't take more than its share in any class.
- **Why:** this is simple and keeps consensus and payment traffic first. `bulk` can starve under sustained honest load, which is acceptable for the MVP.
- **Revisit when:** Phase 2, or sooner if `sync` starvation delays Ithrane's catch-up.

### D10. Identity keys

- **Choice:**
  - Keys are stored as a file in a data directory that the node is given: `kounelid`'s own, or the one an application passes when it links `kouneli-core` in-process (D11).
  - The file is created in one step with mode 0600, so the umask never leaves it readable even for a moment. Creation never replaces existing keys: creators take a lock and look for the file again under it.
  - On load, the node refuses to start if any of these hold:
    - the file is a symlink
    - the file isn't owned by the current user
    - the file is readable by anyone else
    - the directory is writable by anyone else
  - Keys are not encrypted at rest, and no command exports them.
- **Why:** this meets spec §5 (keys never leave the device) with the least machinery.
- **Revisit when:** the Android keystore arrives in Phase 2, or before any shared-machine deployment.

### D11. Control interface and Ithrane integration

- **Control interface:** `kounelid` is controlled over a Unix socket with mode 0600, using length-prefixed frames. There is no network control port.
- **Ithrane integration:** for the MVP, Ithrane links `kouneli-core` in-process. `kounelid` serves relays and testing.
- **Why:** a local socket can't be reached from the network. Running in-process avoids an IPC protocol that nothing else needs yet.
- **Revisit when:** several applications share one node on a device, which means `kounelid` takes clients over IPC.

### D12. Interface exposure

- **Choice:**
  - TCP listeners are off by default and bind only to the addresses configured.
  - UDP broadcast uses only the interface named in the configuration.
  - Reticulum's interface access codes are not in the MVP.
- **Why:** without interface access codes, anyone who can reach a listener can join. Off by default limits that to networks the operator chose.
- **Revisit when:** before any deployment that is exposed to the internet.
- **Browser gateways (D79):** access codes don't fit them, since a code in a public page is public. A gateway relies on its connection cap, its shared budgets and its limits; its origin list protects visitors' browsers, not the gateway.

### D13. State that survives a restart

- **Choice:** only the identity persists. Path tables and known identities live in memory and are rebuilt from announcements.
- **Why:** this avoids stale or corrupted state on disk, at the cost of slower convergence after a restart.
- **Revisit when:** measured convergence time after a restart hurts, most likely on LoRa.

### D14. Link quality

- **Choice:** `link_quality` reports round-trip time and recent loss for peers with an open link, and `None` for every other peer.
- **Revisit when:** Ithrane needs capacity estimates (§11).

### D15. Logging

- **Choice:**
  - The protocol crates don't log.
  - Other crates log packet sizes, hashes and decisions.
  - Payloads and secrets are never logged.
- **Why:** spec §9 forbids logging secrets. Payloads can carry application data.

### D16. Reference pin

- **Choice:**
  - Pin `rns` 1.6.0 by exact version and package hash (ADR 0004).
  - The interop job runs it in its own virtual environment.
  - Upgrades are deliberate PRs.
- **Revisit when:** interop needs a fix that is only in a newer release.

### D17. Test code

- **Choice:**
  - Tests may use `unwrap`, `expect` and indexing, under the exemptions in `clippy.toml`.
  - Integration test files start with `#![cfg(test)]`.
  - Property tests use `proptest` (D4).

### D18. Platforms

- **Choice:** Linux on x86-64 and arm64 for the MVP. macOS is for development only.

### D19. The announce context flag is unsigned

- **Finding:** in the announce layout Kouneli assumes (ADR 0004, *observe*), the context flag isn't signed. The signed bytes are the same whether 32 bytes count as a ratchet or as the start of the app data. So one signature verifies two readings:
  - an attacker can strip a ratchet, whose bytes then lead the app data
  - or promote the first 32 bytes of app data to a ratchet
- **Choice:** accept it for compatibility mode. The MVP never encrypts to an announced ratchet, so neither reading weakens encryption. The docs warn applications that the start of app data isn't authenticated, and a test pins the behaviour.
- **Before Kouneli encrypts to ratchets:** routing must refuse a downgrade. Once a destination has announced a ratchet, a later announce without one is not accepted.
- **Relays spread the first variant (D21).** Both readings share a random hash. Whichever reaches a transport node first is relayed, and the other is then dropped as a duplicate. The downgrade rule must account for that.
- **Revisit when:** the interop rig shows how the reference signs announces, or before ratchets are used.

### D20. Path replacement and replays

- **Choice:**
  - A replay never refreshes a path's expiry or brings back an expired or removed path. A replay is an announce already in the duplicate cache, or the one the current path came from.
  - A replayed copy over fewer hops moves the route but keeps the expiry.
  - A new announce replaces the path when it has no more hops, or when the current path has expired. *D83 changes this: a later announce replaces the path whatever its hops.*
  - Paths may have up to 128 hops (spec §8), counted as received.
- **Why:** hops and the transport ID aren't signed, and which of two announces is older can't be told until the interop rig observes the random hash. These rules keep a recorded announce from holding a path open forever.
- **Admission (spec §8, §13):** these limits bound the risks below. All values are *provisional*.
  - Each interface and the node have a budget of signature checks, keyed only by interface and taken from both or neither.
  - Failed announces lower an interface's score. The score is recorded, but the interface is not muted: on a shared medium, muting would let anyone silence it with garbage.
  - Each identity may change routing state at most once a minute, with a burst of five, across all its destinations. Shortened copies don't count, so relaying copies with fewer hops can't drain an honest identity's budget.
  - Each interface may introduce at most 30 new destinations a minute, with a burst of 60.
  - The node must remove an interface's state when it closes. Past 64 tracked interfaces, new ones are refused.
- **Still open:**
  - Once the duplicate cache has forgotten an older announce, a replay of it at equal hops can still refresh the path. The identity's rate limit slows this, but doesn't stop it.
  - The new-destination rate slows displacement but doesn't prevent it. Each accepted attacker destination still evicts the path that expires first, which may be honest. With many interfaces, the node-wide rate is the per-interface rate times the number of interfaces. Many cheap identities also get around the per-identity limit.
  - Eviction by priority (§8), such as keeping paths from well-scored interfaces, comes with field data.
- **Revisit when:** the rig shows the random hash's timestamp, which allows "older announces are dropped" (§8), and field data shows realistic announce rates.

### D21. Rebroadcasting announces

- **Choice:**
  - Only a node configured with a transport ID relays. End nodes relay nothing.
  - A transport node relays each fresh announce (`New` or `Replaced`) once. It adds one hop and its own transport ID, and leaves the signed payload and the context byte untouched.
  - It doesn't relay duplicates, kept or shortened copies, rate-limited announces, or a copy that would pass 128 hops. Since D136, a copy of an announce that set a path without being relayed is relayed once in its place.
  - Every interface is opened with its kind of medium:
    - A shared medium, such as LoRa or UDP broadcast, gets the relay too when the announce arrived there, or multi-hop paths over one radio would never form. Duplicate suppression keeps the copies from looping.
    - A point-to-point link, such as TCP, never gets its own announce back.
  - Each open interface has a bounded first-in, first-out queue (64, D8). A newer announce for the same destination replaces the queued one in place.
  - A full queue keeps what it has. A newcomer, whatever hop count it claims, never evicts a queued relay. Hops aren't signed, so ordering by them would let anyone jump the queue.
  - A relay that has waited ten minutes (*provisional*) is dropped, not sent late, where it would act as a replay.
  - Relayed announces get a share of the interface's bitrate: 2% (spec §8).
    - The budget starts empty and refills continuously, with room for at least one full packet.
    - Reopening an interface keeps its budget, so a flapping interface gets no fresh burst.
    - On a 1,200 bit/s link that is 3 bytes a second, so the first minimal relay goes out after about a minute.
- **This is not a duty-cycle limiter.** EU bands allow 1% or 0.1% duty cycles (spec §7), below this 2% share, and bytes don't count LoRa's preamble and coding. RADIO-1 must be enforced per radio by `kouneli-iface`, which may also lower the share. Relays are best effort: one the radio then refuses is lost.
- **Not yet:**
  - Random delays before relaying, retries, and suppressing a relay once a neighbour has relayed the same announce. The reference does some of these (ADR 0004, *observe*).
  - The node's own announces don't share this budget yet. `kouneli-core` must queue them through it when it sends them.
  - A flood can still fill a queue's free space, admitted at the new-destination rate (D20), ahead of later honest relays.
- **Revisit when:** the interop rig shows the reference's relay behaviour, or field data shows announces crowding out traffic.

### D22. Encrypted single packets and delivery proofs

- **Choice:**
  - **Layout.** A single packet to a destination carries a fresh ephemeral X25519 key, then a token. The key goes first, and the token's key split and the 64-byte HKDF output are *observe*.
  - **Token key.** It is HKDF-SHA256 over the shared secret, salted with the recipient's identity hash, with empty info (*observe*).
  - **Size.** A plaintext over 383 bytes is refused, never split (API-1). The largest one fills a 464-byte plain payload exactly.
  - **Checks before any key operation.** Length, block alignment and the ephemeral key's encoding are checked first.
  - **Canonical ephemeral keys.** The key must be canonically encoded. X25519 ignores its top bit, so otherwise anyone could make a second copy from different bytes. That copy would have a new hash, slip past duplicate suppression, and be delivered twice.
  - **Errors.** Every failure to open returns the same error value. Timing shows how far a payload got, but only through checks on public data.
  - **Delivery proofs.** A proof is the 32-byte packet hash, then the recipient's Ed25519 signature over it (*observe*). It parses only at exactly 96 bytes. (Proof packets for single packets may also be implicit, the signature alone: D52.) Kouneli signs proofs only for packets it hashes itself, so the identity key never signs arbitrary 32 bytes on request.
- **What it doesn't give:**
  - **Sender authentication.** Anyone can seal to anyone, so Ithrane signs its own messages.
  - **Forward secrecy.** There is none if the recipient's identity key leaks, until ratchets (D19).
  - **Replay protection.** Only the receiver's duplicate suppression stops replays.
  - **Key separation.** Ithrane must not sign 32-byte digests with an Kouneli identity key: its own keys are separate.
- **Not yet:**
  - **Ratchets (D19).** A destination that requires them won't accept these packets.
  - **Proof packets.** How a proof is addressed on the wire: D47.
- **Revisit when:** the interop rig decrypts a reference-sealed packet and checks a reference proof.

### D23. The link handshake

- **Choice:**
  - **Packets.** These match ADR 0004's sizes: an 83-byte request, a 115-byte proof, and an RTT packet. D50 adds the reference's 3 signalling bytes to both. The layouts, context values (0xFF for the proof, 0xFE for the RTT) and the link ID's inputs are *observe*.
    - **Request:** the initiator's fresh X25519 key, then a fresh Ed25519 key, 64 bytes exactly (or 67 with signalling, D50).
    - **Proof:** the destination identity's Ed25519 signature, then the responder's fresh X25519 key.
    - **RTT:** the initiator's measured round trip, sealed on the link.
  - **Link ID.** The request's packet hash, truncated to 16 bytes. Relays change neither, so both ends agree.
  - **What the proof signs.** The link ID, the responder's X25519 key and the identity's Ed25519 key: 80 bytes. ADR 0004 states the first two; adding the signer's key is *observe*. No other Kouneli signature covers 80 bytes (delivery proofs sign 32, announces at least 100), so one can't stand in for another.
  - **Key.** HKDF-SHA256 over the shared secret of the two fresh X25519 keys, salted with the link ID, with empty info (*observe*). The identity key only signs, which gives forward secrecy (§9).
  - **When a link opens.** The initiator's link opens when the proof verifies. The responder's opens when the RTT packet decrypts, or the initiator's first message does (D25); either shows the initiator holds the key. Until then it sends nothing.
  - **Failures don't close anything.** A forged proof or RTT packet leaves the handshake waiting, so an attacker can't cancel it with junk.
  - **One proof per request.** Once a proof is accepted, the pending link is spent: later proofs are refused and its secret is dropped.
  - **Lost RTT packets.** The initiator's link opens before the responder's. A waiting responder also takes the initiator's first message as confirmation (D25), so a lost RTT packet costs nothing once the initiator sends. The responder accepts the RTT packet once.
  - **Replayed requests.** `respond` would answer a replayed request with a second link under the same ID and a different key. The caller refuses a request whose link ID it already holds, or resends that link's stored proof if it is still waiting.
  - **The RTT token isn't data.** The token's MAC doesn't cover the context byte, so the RTT packet could be relabelled as data. Each end remembers the RTT packet's token and refuses it as data.
  - **Checks before key work.** Packet type, address, context, length and key encodings come first, then the signature, then Diffie-Hellman. Keys must be canonical and not low-order.
  - **Round-trip time.** The initiator measures from request to proof and sends it as a MessagePack 64-bit float in seconds (*observe*). The responder measures from proof to RTT packet itself and ignores the value, so it parses no float from the network.
  - **Size.** A link packet carries at most 415 bytes of plaintext (`LINK_MDU`), the most whose token fits a plain payload. Larger is refused, never split (API-1).
  - **No I/O.** `kouneli-link` takes the time in microseconds and returns packets. Tables, timers and sending belong to the caller.
- **What it doesn't give:**
  - **Protection against replay, relabelling and reflection of data.** The MAC covers neither the packet type nor the context byte, and both ends use one key (*observe*). So a data packet can be replayed once duplicate suppression forgets it, relabelled with another context, or reflected to its sender, where it opens. Duplicate suppression by packet hash doesn't help against relabelling, because the hash includes the context. Acknowledgements must fix this before new contexts are added: they number their packets, suppress duplicates per link by token MAC, and make each context's plaintext say what it is.
  - **Rate limits on requests and proofs.** Each request costs the responder a key exchange and a signature. Each forged proof costs the initiator a signature check, and link IDs are visible on the air. `kouneli-core` must put both under the per-interface and node-wide verification limits that announces use (§8), and the link table holds at most 1,024 links (D8).
  - **A check that the destination is the responder's,** or that the initiator's destination and identity belong together. Callers pass both from their own tables.
  - **Initiator authentication.** The responder learns nothing about who opened the link.
- **Not yet:**
  - **The link table:** timeouts for pending handshakes, keepalives and closing. These come with acknowledgements on links.
  - **The initiator's Ed25519 key** is checked and then dropped, so identifying over a link and initiator signatures come later.
  - **Link MTU discovery.** Requests with signalling bytes are refused. If the rig finds that `rns` 1.6.0 always sends them, that comes first.
  - **Links to a destination that charges a request cost** (ADR 0004). Those are still reached with single packets.
  - **Relayed link proofs.** Transport nodes verify them (§8) once `kouneli-route` keeps a link table.
  - **The RTT packet's size.** Kouneli's is 83 bytes; ADR 0004's 99 bytes suggests a longer plaintext. The rig decides.
- **Revisit when:** the interop rig opens a link with the reference in both directions.

### D24. Acknowledged messages on links

- **Choice:**
  - **Sequenced messages only.** Application data on a link travels as numbered messages, each in an envelope: a 2-byte message type, a 2-byte sequence number and a 2-byte length, then the message (*observe*). They are sent with the channel context, 0x0E (*observe*). Unsequenced link data is neither sent nor accepted, so the D23 replay fix can't be bypassed with another context.
  - **A message type per direction.** The initiator's messages have type 1 and the responder's type 2, and each end accepts only the other's. Both directions share one key (D23), so without this a packet reflected back to its sender would be delivered there as the peer's message. The real message with that number would then be dropped as a duplicate, and its sender would get a valid acknowledgement for a message never delivered. The type sits inside the encrypted envelope, so it can't be changed. These are Kouneli's own values; reference peers' raw link packets are refused anyway.
  - **Size.** A message holds at most 409 bytes (`CHANNEL_MDU`): the 415-byte link plaintext less the envelope. Application messages get one byte less, for their frame (D26).
  - **Acknowledgements.** The receiver proves each message packet it opens with a delivery proof: the packet hash, then a signature by its link signing key (D22's layout, *observe*). The responder signs with its identity key and the initiator with the fresh Ed25519 key from its request, which it now keeps. Proofs are signed only for packets that decrypt and parse, and are checked against an outstanding packet's hash before the signature.
  - **Retransmission.** A message unacknowledged after the timeout is sealed again with a fresh IV, so duplicate suppression by packet hash doesn't drop the retry. An acknowledgement of any of its transmissions counts. The timeout is two and a half round trips, at least half a second, doubling each try up to a minute. After five tries the link has failed and the caller closes it. All *provisional*. *Changed by D148: only messages within 8 of the oldest unacknowledged one are sent again.*
  - **Window.** A sender may send up to 8 sequence numbers past its oldest unacknowledged message (*provisional*), matching the receiver's window. *Changed by D147: up to 64 on a fast interface where the receiver allows it with a window frame.* Counting outstanding messages instead would let acknowledgements that arrive out of order push the sender past what the receiver accepts. A full window returns `WindowFull`, and the caller queues.
  - **Order and duplicates.** Messages are delivered in sequence order. Ones that arrive early wait within the window. A message up to a window behind the next expected one is proved again, so a lost acknowledgement doesn't stall the sender, but it is never delivered twice. One further back, or beyond the window, is refused without a proof: the sender's window can't reach it, so only a replay sends it.
  - **No wrapping.** Sequence numbers don't wrap. After 65,536 messages a link refuses to send more (`Exhausted`) and the caller opens a new one. A replay can never reuse a number, which a wrapping counter would allow after 65,536 messages.
  - **Round-trip time.** Each acknowledgement of a first transmission updates a smoothed round-trip time (one eighth of each new sample). Retransmissions give no sample.
  - **Memory.** Each link holds at most 8 outstanding messages with their transmission hashes and 8 early ones: about 10 KiB, so about 10 MiB for a full table of 1,024 links (D8). *Changed by D147: more than 8 ahead only while the table holds fewer than 8,192 early messages in all, about 3.3 MiB more; and up to 64 outstanding where a peer allows it.*
  - **Retries are all or nothing.** `poll` records a retry only once every due message has been sealed, so an error loses none.
  - **No I/O.** The caller passes the time, sends the packets returned and calls `poll` when `next_deadline` passes.
- **What it doesn't give:**
  - **Deniability.** The responder acknowledges with its identity key, so an initiator collects signatures showing the identity received each packet, and can show them to others. The initiator's acknowledgements prove only that its fresh key received a packet, not who it is.
  - **One copy of the identity key per responder link.** Each holds its own copy of the identity's signing secret, wiped when the link is dropped and never printed. A shared signer can replace the copies when `kouneli-core` owns the keys.
  - **Interop with a reference peer's raw link packets.** They are refused. If the interop suite needs them, they get their own context handling.
  - **Signing cost.** A replay of a message within a window of the next expected one costs a signature and a proof packet. Older replays cost a decryption only. `kouneli-core` rate-limits link packets per interface (D23).
  - **Adaptive windows and loss figures.** The window is fixed, and loss for `link_quality` (D14) is counted by `kouneli-core` from retries.
- **Not yet:** keepalives, closing a link and the link table (D25).
- **Revisit when:** the interop rig exchanges channel messages with the reference, or the simulator shows the window or timeouts hurt LoRa links. (The rig confirmed the envelope, context 0x0E and the 96-byte acknowledgement both ways: ADR 0004.)

### D25. The link table

- **Choice:**
  - **One table, no I/O.** `LinkTable` holds every link a node has, open or opening, keyed by link ID. Callers hand it link packets and the time, and send what it returns. It reports links opening, messages arriving and links closing as events.
  - **Size and shares.** At most 1,024 entries (D8). Links that peers start may fill at most three quarters of the table, and those still in their handshake at most a quarter (at least one). A quarter is always left for links this node opens, even if peers complete their handshakes to dodge the first share. A full table refuses new links (`TableFull`) and never evicts an open one.
  - **Replayed requests.** A request for a link ID the table already holds is refused before any key work. If that link is still waiting, the stored proof is sent again instead, in case the first was lost.
  - **Lost RTT packets.** The RTT packet is sent once. A waiting responder takes the initiator's first message as the same confirmation: only the initiator's key can produce a message of the initiator's type (D24). An initiator that never sends leaves the responder to time out, and its own link then goes stale. Resending the RTT packet until the responder spoke would have closed links that are simply idle, since an established responder has nothing to send.
  - **Handshake timeout.** A handshake that hasn't finished 60 seconds after it started is dropped without a close (*provisional*): a pending request has no key, and a waiting responder has no confirmed peer. Lost requests aren't resent; the caller starts again after the timeout.
  - **Keepalives.** After 360 seconds without hearing from the responder, the initiator sends a keepalive, and resends it on the channel's retry wait (D24) until answered. The responder answers. A link that hasn't heard from its peer for 720 seconds is closed with a close packet (*observe*). Only the initiator asks and only the responder answers, so a keepalive reflected back to its sender is refused.
  - **Counted, sealed keepalives.** A keepalive is sealed: a marker byte, 0xFF to ask and 0xFE to answer, then a 4-byte counter, in context 0xFA. The responder answers only an ask with a higher counter than any it has answered. The initiator accepts only an answer to an ask it sent and hasn't had answered. So neither a forged nor a replayed keepalive holds a dead link open. The reference appears to send a one-byte keepalive in the clear (*observe*). If the rig shows it won't accept these, the rule stays that no unauthenticated or replayed packet counts as activity.
  - **Closing.** A close packet seals the link ID in context 0xFC (*observe*). A received one closes the link only if it decrypts to that link's own ID. A link whose message runs out of tries is closed and a close is sent. *Added by D148: so is one that holds 8 messages or more behind the same gap for twelve minutes.* A local sealing failure drops the link (`Failed`) rather than retrying in a tight loop.
  - **Hearing from the peer.** Only new packets that authenticate count: a message not seen before, an RTT packet that decrypts, an acknowledgement whose signature checks, an answered keepalive. A duplicate message is still acknowledged but doesn't count. Time running backwards never moves this back.
  - **Events.** Every link the table removes is reported once as `Closed`, including one that never reported `Established`. A link the caller closes is not reported.
- **What it doesn't give:**
  - **Who the initiator is.** Inbound links are known by ID only, until links can identify their initiator.
  - **Fair shares between peers.** One peer may hold all the links peers can start. Per-identity limits need the initiator's identity; until then `kouneli-core` limits link requests per interface (D23).
- **Revisit when:** the interop rig keeps a link open and closes it with the reference, or field data shows the timeouts hurt LoRa links. (The rig confirmed the close in 0xFC both ways. The reference's keepalives are one clear byte, and it closes quiet links far sooner than 720 seconds on fast networks: ADR 0004, D51.)

### D26. Chunked transfer

- **Choice:**
  - **Its own crate.** `kouneli-transfer` splits payloads larger than one message, reassembles them and enforces the D8 limits. It depends only on `kouneli-types` and `kouneli-crypto`; `kouneli-core` carries its frames as link messages. `kouneli-link` stays within its budget, and the code that guards the most memory has its own budget and review.
  - **Over link messages.** A transfer travels as acknowledged link messages (D24), which are already reliable, in order and authenticated. So a chunk needs no offset and no retransmission of its own.
  - **Frames.** Every message on an Kouneli link starts with a frame byte (Kouneli's own layout, not the reference's):
    - 0x00, an application message;
    - 0x01, a transfer's start: its 4-byte ID, 4-byte total size and the payload's SHA-256;
    - 0x02, a chunk: the transfer ID, then the next bytes;
    - 0x03, the sender abandoning a transfer, by ID;
    - 0x04, the receiver refusing or dropping one, by ID.
    - *Added by D137 and D147: 0x05, the receiver's receipt, by ID; 0x06, the receiver's window, a 2-byte span, sent when it widens.*
  - **Size.** An application message on a link holds at most 408 bytes: the 409-byte channel message less the frame byte. That is what `max_payload` reports over a link. A chunk carries 404 bytes.
  - **Limits before allocation.** A start states the total size. One over 8 MiB, past 4 transfers or 8 MiB from that peer, past 32 transfers in all, or past 32 MiB reserved in all is refused before anything is allocated, and the sender is told. The per-peer byte limit is new in D8: without it one link could reserve the whole 32 MiB.
  - **Memory.** A transfer's buffer grows by doubling as chunks arrive, but never past the stated size, and through fallible allocation, so memory held never exceeds what was reserved. A chunk that would pass the stated size drops the transfer.
  - **IDs.** A sender's transfer IDs on a link increase and are never reused, so a refusal can't name a newer transfer. A start whose ID doesn't increase is refused, and drops the transfer it names.
  - **Refusals.** The receiver tells the sender at most once per ID, and only for an ID that peer started. Chunks for IDs never started, or already refused, get no reply, so junk earns nothing back.
  - **Integrity.** The finished payload must hash to the start's SHA-256, or it is dropped and refused. Each chunk is already authenticated by the link; the hash catches assembly mistakes and names the payload end to end.
  - **Stalls and slow transfers.** A transfer with no chunk for 120 seconds is dropped and its reservation freed. A transfer must also finish within 120 seconds plus its size at 512 bytes a second, so trickling chunks can't hold a reservation forever: 8 MiB gets about 4.6 hours. Both are *provisional*. Large transfers over LoRa are out of reach anyway (§13).
  - **Peers.** Reassembly is keyed by the caller's peer key, which for now is the link, and the caller drops a peer's transfers when its link closes.
  - **No I/O.** Like the link table, it takes the time from the caller.
- **What it doesn't give:**
  - **Interop with the reference's own transfer protocol.** The reference uses its own contexts and part hashing for large transfers. Kouneli-to-Kouneli transfers don't need it; the interop suite will say whether the MVP does.
  - **Fairness between peers.** Peers are links until links identify their initiator (D25). One link reserves at most 8 MiB, but a peer with four links can reserve the whole 32 MiB until its transfers finish or time out. *Changed by D146: a start that doesn't fit may drop transfers from links over their fair share.*
  - **Resuming.** A dropped transfer starts again from the beginning.
  - **Low-bandwidth refusal** (§13). Refusing large transfers on interfaces flagged as low bandwidth is `kouneli-core`'s job, since only it knows the interface.
- **Left to `kouneli-core` and the spec:**
  - **An API.** Spec §12 says applications ask for chunked transfer explicitly but has no call for it, nor the "necessary" flag §13 mentions. That is a protected §12 change, needed before `kouneli-core` offers transfers.
  - **Sequence numbers.** An 8 MiB transfer is about 20,800 link messages, and a link carries at most 65,536 (D24). `kouneli-core` checks a link has enough left before starting a transfer, or opens a new link.
  - **Bytes upward and outward.** A delivered transfer frees its reservation at once, so the inbound stream's 8 MiB byte limit (D8) must count it. The outbound queue counts messages, not bytes, so it needs a byte limit before it holds transfers.
  - **Refusals and stalls.** The caller sends `Refused::reply` and a refusal for each transfer `poll` drops, stops an `Outgoing` when its peer refuses it, and calls `drop_peer` when a link closes.
- **Revisit when:** Ithrane or the interop suite needs the reference's transfer protocol, or field data shows the stall timeout or limits hurt.

### D27. TCP and UDP interfaces

- **Choice:**
  - **Three steps.** First the parts with no I/O: TCP stream framing, the description of each interface, and UDP datagram checks. Then the Tokio drivers (D1), with their dependency patch. Radio limits (RADIO-1) and the amateur-band rule (CRYPTO-1) come with RNode, right after the MVP: TCP and UDP carry neither. Until the RNode driver enforces duty-cycle and dwell limits and refuses encryption on amateur bands, no radio interface can be opened, and the Phase 1 gate can't pass. `kouneli-sim` enforces RADIO-1 only for simulated radios.
  - **TCP framing.** A TCP stream carries packets in HDLC-style frames: a 0x7E flag before and after each packet, with 0x7E and 0x7D in the packet escaped as 0x7D followed by the byte XOR 0x20 (*observe*). The decoder is strict:
    - It never holds more than one packet's worth of bytes (500, the MTU).
    - A frame that grows past that is dropped up to the next flag.
    - An escape followed by anything but an escaped flag or escape drops the frame.
    - Bytes before the first flag, and empty frames, are ignored.
    - Dropped frames are counted, so the interface's score can fall (§8).
  - **UDP.** One packet per datagram, as on the reference (*observe*). A datagram larger than the MTU or smaller than a header is dropped before parsing.
  - **Each interface's description.** Its kind, its largest packet, a bitrate for the announce budget, and whether its medium is shared: UDP broadcast is shared, a TCP connection is point to point (D21). Payload limits follow from the packet size and delivery mode (§6, §12), not the interface, until RNode adds a smaller single-frame size (§11).
  - **Who connects interfaces.** ADR 0003 keeps the runtime out of `kouneli-core`: `kounelid` connects `kouneli-core` to `kouneli-iface`, and maps each description to routing's `Medium`, since `kouneli-iface` may not depend on `kouneli-route`. `kouneli-core` therefore no longer lists `kouneli-iface` as a dependency. Spec §3 lets `kounelid` depend only on `kouneli-core`, which contradicts ADR 0003; a spec patch must let `kounelid` depend on `kouneli-iface` before the drivers land.
  - **Drivers.** A TCP driver bounds its reads, which bounds the frames each read yields, and closes a connection that sends no valid frame for a while, since noise before the first flag isn't counted as a drop. A UDP driver reads into a buffer of at least the MTU plus one byte, so an oversized datagram is seen and dropped rather than cut.
  - **Bitrates.** TCP and UDP default to 10 Mbit/s for the announce budget (*provisional*), and the configuration may set the real figure.
- **What it doesn't give:** link MTU discovery, KISS framing, IPv6 multicast discovery like the reference's auto interface, and interface access codes (D12).
- **Revisit when:** the interop rig exchanges packets with the reference over TCP and UDP.

### D28. TCP and UDP drivers

- **Choice:**
  - **One `Interface` per peer or socket.** A driver hands its user an `Interface`: an ID the caller chose, its kind, a bounded queue of packets received, and a bounded way to send. A TCP connection, accepted or dialled, is one interface; a UDP broadcast socket is one interface.
  - **Bounded queues that drop, not block.** Each direction holds at most 64 packets (*provisional*). A full inbound queue drops the newest packet, and a full outbound queue refuses it; both are counted. A slow consumer never makes a reader buffer without limit, and a slow peer never blocks the node.
  - **Two tasks per interface.** A reader and a writer, on the caller's Tokio runtime (D1); the drivers panic outside one, as Tokio does. Either ending stops the other and closes the connection, and the interface reports itself closed.
  - **TCP.** Frames as D27. Reads are at most 4 KiB, which bounds the frames one read yields. Listeners bind only the addresses configured and are off unless configured (D12). All values below are *provisional*.
    - **Accepted connections are untrusted.** An acceptor holds at most 16 connections, and at most 4 from any one address; one past either is closed at once. Since D119 an IPv6 address counts by its /64, and a /48 holds at most 8. Slots are reserved in one step, so concurrent accepts can't pass a limit, and freed when the connection ends. An accepted connection that delivers no valid frame for 600 seconds is closed, since noise isn't counted as a drop.
    - **Dialled connections** are the node's own choice: no idle timeout, TCP keepalive on, and dialling gives up after 10 seconds.
    - **Every connection** is closed if one write waits 30 seconds for the peer to read.
    - **Accept errors,** whether a connection failed while being accepted or the node ran out of file descriptors, go to the caller, who waits a moment before accepting again.
  - **UDP.** One packet per datagram. Reads use a buffer of the MTU plus one byte, so an oversized datagram is seen and dropped (D27). The socket sends to the configured broadcast address. Receive errors are counted and waited out, and 16 in a row close the interface.
  - **Hearing broadcasts.** On Linux and BSD a socket bound to a unicast address doesn't receive subnet broadcasts, so a UDP interface that should hear its neighbours binds the unspecified address on its port. That listens on every network interface, which D12's "only the interface named" can't promise; operators firewall the port instead. The socket also hears its own broadcasts.
  - **Self-heard packets.** Routing suppresses duplicate announces (D20), but there is no duplicate suppression for other packets yet (`SEEN_PACKETS_MAX` in D8 is reserved for it). `kouneli-core` must add it before UDP interfaces carry relayed traffic, or a node could relay its own packets back out.
  - **The acceptor and routing.** Routing tracks 64 interfaces with admission state by default and at most 256 (D8, D20), counting configured ones; the 16 accepted connections leave room for them.
  - **No reconnection here.** A dialled TCP interface that closes stays closed; `kounelid` decides when to dial again. That keeps retry policy with configuration.
- **What it doesn't give:** reconnection with backoff, eviction of a poor peer to make room for a new one, interface access codes (D12), TLS, and IPv6 multicast discovery. A peer that sends one valid frame within each idle period keeps its slot; per-interface scoring in `kouneli-core` closes interfaces whose packets keep failing.
- **Revisit when:** `kounelid` and the interop rig run the drivers against the reference, or the queues or timeouts drop traffic under normal load. (The rig runs both against the reference over TCP, and UDP unicast, on 127.0.0.1: ADR 0004. UDP broadcast and self-heard packets are untested.)

### D29. The core and its backend

- **Choice:**
  - **Four places.**
    - `kouneli-core` keeps the section 12 API: `Network`, `Inbound`, the backend trait, and the `Network` implementation that dispatches to a backend.
    - A new crate, `kouneli-node`, is the Reticulum-compatible backend: a node engine with no I/O that wires routing, links, transfers, identity, duplicate suppression and outbound priority.
    - `kouneli-sim` drives `kouneli-node` over simulated links as the second backend, and runs the `spec/vectors/` conformance runner against both.
    - `kounelid` connects `kouneli-core`, `kouneli-node` and `kouneli-iface`.

    `kouneli-core` stays within its 1,500 lines and holds no engine code, and the engine is tested without sockets. The human approved the split and its spec section 3 rows.
  - **The priority class travels with the payload.** Reticulum packets have no field for Kouneli's classes (§11), and the section 12 inbound rules need the sender's class. So every Kouneli application payload starts with one class byte inside the encryption: 0 for `control` up to 4 for `bulk`. Relays can't change it, and a payload with an unknown class byte is dropped. The class is whatever the sender claimed (D9).
  - **Sizes.** The class byte costs one byte, so `max_payload` reports 382 bytes for a destination reached with single packets and 407 over a link (D24, D26). Ithrane's 380-byte cap still fits.
  - **Destinations.** Each subscribed aspect is a destination of the node's identity (§5), announced once subscribed. Sending to a destination with no known path returns `NoPath`.
  - **Who sent it.** An inbound message's sender is `from: Option<IdentityHash>`, set only when Kouneli has authenticated the sender. Single packets are anonymous (D22), so it is `None` until links can identify their initiator. Ithrane's placeholder has a plain `IdentityHash`, so Ithrane changes to read the sender from its own signed payloads.
  - **`Inbound`.** Its methods take `&self`, and it reports `len`, `is_empty` and `dropped`, as Ithrane's placeholder does. A stream ends when its last handle is dropped, freeing what it holds. Streams are made only by local `subscribe` calls, never by the network.
  - **The byte budget.** Messages are copied when delivered, so the budget counts what is held. When a message doesn't fit, nothing is evicted unless that makes room: the arrival alone is dropped. Eviction only takes from the arrival's own stream, so one busy stream can hold most of the budget; chunked transfers delivered through streams will need a share per stream.
  - **Sends are lazy.** A `send` future does nothing until awaited, like the `async fn` §12 writes. Closing, or dropping the node, refuses sends, ends streams and registers nothing more.
  - **Sends.** `send` checks the size and queues the payload in its class's outbound queue (D9), and its receipt means accepted. Delivery proofs reach receipts later.
  - **Order of work.** First the `kouneli-core` API with `Inbound`, tested against a stub backend. Then `kouneli-node` in parts. Then the simulator backend and the vector runner, which closes Phase 0 item 9. `kounelid` last.
- **Not yet:**
  - **`kouneli-ffi`** will need `kouneli-node` too, a spec section 3 change for Phase 2.
  - **Interop with reference applications.** They don't speak Kouneli's class byte; the interop suite (item 14) covers announces, links and single packets.
- **Revisit when:** native mode (§4) carries the class in a header, or Ithrane needs the extra byte.

### D30. The node engine, first part: single packets

- **Choice:**
  - **No I/O.** `kouneli-node`'s `Engine` takes packets with the interface and time they arrived on, and hands back frames to send, one at a time in priority order. A `NodeBackend` wraps it behind a lock and implements `kouneli-core`'s backend trait. `kounelid` and `kouneli-sim` drive it.
  - **Identity and destinations.** The engine holds the node's identity keys. Each registered aspect becomes a destination of that identity (§5), announced at once and whenever an interface opens. Every destination is announced again 10 minutes after the last of those (*provisional*). Each announce's random part is fresh random bytes; whether the reference puts a timestamp in it is *observe* (ADR 0004).
  - **Own announces skip the bandwidth budget.** There is one per destination per interface every 10 minutes, so they are few. They leave ahead of data, at most 256 wait, and any dropped are counted. Relayed announces keep their budget (D21).
  - **Announces in.** Each is admitted for verification first, then verified (D20), then handed to routing. One that fails verification lowers its interface's score. The node's own announces heard back give it no path to itself. Packets from an interface that isn't open are ignored.
  - **Single packets.** A send needs a path and the destination's identity, both learned from its announce; otherwise it returns `NoPath`. The class byte (D29) and the payload are sealed for the destination's identity (D22) and sent on the path's interface. A single packet to one of the node's destinations is opened, its class byte read, and the payload delivered to the aspect's stream with no sender.
  - **Checks before decryption.** A data packet is opened only if it is a single packet to one of the node's destinations, its context byte is 0, it isn't a duplicate, and its interface has budget left. The encryption doesn't cover the context byte, so without that check a captured packet could be delivered again under each other value.
  - **Duplicate suppression.** The hashes of the last 65,536 packets that opened are kept (D8), and a repeat is dropped before any work. A hash is kept only once its packet opens, so junk can't flush the cache, though a peer sealing many real packets can. Replay protection for single packets is only this window (D22). Announces keep routing's own duplicate cache (D20).
  - **An inbound budget per interface.** At most 100 packets a second from each interface are opened (*provisional*), so one peer can't spend the node's CPU or flood a stream with a claimed class (D9). Duplicates are dropped before they spend it. *Changed by D147: 1,000 a second on interfaces of 1 Mbit/s or more, and at most 4,000 over all of those.*
  - **Outbound priority.** One queue per class, 256 packets each (D8), drained strictly highest first (D9). A full queue returns `QueueFull`. Announces go out ahead of every class. If the driver can't take a frame, it is lost and the driver counts it (D28).
- **Not yet:** links, chunked transfers and delivery proofs; forwarding packets for other nodes (the node is an end node, relaying only announces if given a transport ID); interface scoring beyond announces; the keys file (D10); stopping the announces for an aspect whose stream has ended. A transport node's driver calls `next_frame` whenever an interface can take a frame, since relays wait on budgets rather than the announce timer.
- **Revisit when:** the simulator backend runs the conformance vectors, or Ithrane needs links.

### D31. Links in the node engine

- **Choice:**
  - **Opened on first send.** The first time an application sends to a destination, the payload goes as a single packet and the node starts a link to it (D23, D25). Later sends use the link once it is open, so messages to frequent peers are acknowledged and sent again until they arrive (D24). The link table's timers close links that go quiet, and the node closes links it opened once they carry nothing for 6 minutes (D43). A setting turns this off, for media where each handshake's airtime matters, such as LoRa.
  - **One limit.** `max_payload` stays 382 bytes over a link too (D29), so what an application is told never changes with the link's state. A link message is a transfer frame for an application message (D26) holding the class byte and the payload. Larger payloads wait for chunked transfer.
  - **Fallback.** A send on a link that can't take it (its window full, its sequence numbers used up, or not yet open) goes as a single packet instead.
  - **Which way messages flow.** The responder delivers link messages to the stream of the destination the link was opened to. The initiator delivers nothing from a link: a reply goes the replier's own way, by its own single packet or link, so the initiator has no stream to name.
  - **Neighbours only** (lifted by D42, which lets links cross relays). A link starts only to a destination one hop away, until the node forwards for others; further destinations get single packets. A link whose destination's path moves to another interface or beyond a hop is closed at the next send, and a new one starts. *(Changed by D86: the link is left, and closes once idle.)* So is a link that has used up its sequence numbers (D24). A request that finds no room in the queue is abandoned, so it doesn't block another until the handshake times out.
  - **Interfaces.** A link's packets go out on the interface its path used (initiator) or its request arrived on (responder). Requests and packets for links the node holds count against the interface's inbound budget (D30) before any key work; packets for links it lacks are dropped without counting. A message goes in its own class. Handshake, acknowledgement and keepalive packets, and retries, queue in the `control` class, as the link table doesn't say which class a retry carries. *Changed by D60: a retry now goes in the highest class of the messages waiting on it. Acknowledgements stay in `control`.* A peer can make this node send acknowledgements in `control` at up to the inbound budget, and a replayed link packet spends budget before the link finds it a duplicate; both are bounded by the budget, like junk single packets, until reserved capacity per class (D9) arrives. A request repeated on another interface keeps the first interface, so a replay can't move a link.
  - **Link quality.** `link_quality` reports the smoothed round-trip time of an open link the node started to that peer's identity (D14). Loss isn't counted yet, and reads as 0 until it is. Once the link closes idle (D43) the peer reads `None`.
  - **Losses.** Messages a link hasn't had acknowledged when it closes are lost, though `send` accepted them; applications that need certainty confirm end to end, as Ithrane does.
  - **Timers.** A send or a received packet can bring `next_wake` earlier, so a driver reads it again after each.
- **Not yet:** chunked transfers over links; delivery proofs reaching receipts; identifying the initiator, so a responder learns who it talks to (D25).
- **Revisit when:** Ithrane needs replies on the same link, or the simulator shows link handshakes cost more than they save.

### D32. Transfers over links: deferred

- **Choice:** chunked transfers over links wait until after the MVP. Ithrane's M2 sends nothing over 380 bytes, and catch-up goes one block or transaction per message. Its first need is state sync after the MVP (Ithrane D-14), with snapshots of megabytes that Ithrane will chunk above 8 MiB itself. `kouneli-transfer` (D26) stays ready.
- **Design kept for then:**
  - **API.** A §12 `send_transfer(to, class, payload, urgency)` with a default body that returns `Unsupported`, so Ithrane's own `Network` implementations (its simulator and a test fake) don't break. `urgency` is an enum such as `Normal` or `Necessary`, which Ithrane prefers to a flag. This is a protected change.
  - **Class.** The payload starts with the class byte (D29), so an application may send 8 MiB less 1 byte. It arrives whole on the destination's stream with its class.
  - **Neighbours only,** on the link this node opened (D31). It waits for the link if one is opening, and is dropped if the link fails.
  - **Outbound limits.** The receiver's D8 limits mirrored: 4 per destination, 32 in all and 32 MiB in all, else `QueueFull`. One transfer is in progress per link, and its frames go in its class.
  - **Window.** A frame goes out only when the class queue has room. A frame refused for a full window is held and sent first next time.
  - **Sequence numbers.** A transfer starts only if the link has a sequence number left for every frame; otherwise a new link opens. This needs a small `kouneli-link` accessor for the sequence numbers left.
  - **Refusals and closes.** A refusal drops the transfer. A closed link drops its transfer and the receiver's reassembly for it. The receiver refuses each stalled transfer.
  - **Low bandwidth (§13).** Interfaces under 1 Mbit/s refuse transfers not marked necessary.
- **Revisit when:** Ithrane starts state sync (its D-14).
- *Superseded by D137, which builds it with D42, D60, D61 and D86 applied.*

### D33. The node runner

- **Choice:**
  - **A library in `kounelid`.** Ithrane links Kouneli in-process (D11), so the code that drives the engine over real interfaces is a library that both Ithrane and the daemon use. It lives in `kounelid`, the only crate allowed both Tokio's runtime and `kouneli-iface` (§3, ADR 0003). `kounelid` reaches the types it names through re-exports from `kouneli-core`, `kouneli-iface` and `kouneli-node`, not new dependencies.
  - **`Node`.** `Node::start` builds the engine with the caller's keys and inbound settings and spawns one driver task on the caller's Tokio runtime. The node offers:
    - the §12 `Network`, as a `NetworkHandle` that exposes nothing else, so an application can't take the engine's lock and hold it across an await;
    - `inspect`, which runs a closure on the engine for status and tests, so the lock can't be held across an await;
    - `register`;
    - fresh interface IDs, never reused;
    - `add_interface` for any `kouneli-iface` interface, with at most 16 waiting to be added. An interface that routing has no room for (64 by default), or whose ID is in use, is closed and counted;
    - `shutdown`, which also happens on drop.
  - **One driver task** owns the interfaces. It waits for a packet, a closed interface, a new interface, a send or the engine's next timer, then feeds them to the engine. It takes at most one packet from each interface per wait, so no interface starves the others. It never holds the engine's lock across a wait.
  - **Waking on sends.** `NodeBackend` calls a hook after each send or registration that queued something, including a refused send that queued a link's close, and the hook wakes the driver.
  - **Back-pressure.** A frame leaves the engine only for an interface whose queue has room, using `Interface::has_room` and `Engine::next_frame_where`. Frames for a full interface wait in the engine's bounded queues, and the driver looks again 5 ms later. A burst never overflows a driver queue and drops frames.
  - **Sharing the queues.** While more than one interface is open, frames for one interface may fill at most three quarters of each class queue and of the announce queue. A peer that reads slowly but within the write timeout (D28) then only fills its own share, and sends to the others go on. Sends to it get `QueueFull`.
  - **Periodic announces keep their time.** Opening an interface announces on it at once but no longer puts off the periodic announce on the others, since a peer can make an interface open by connecting.
  - **A driver that ends** for any reason, a panic included, stops the node, so sends are refused rather than queued with nothing to take them.
  - **Closing.** An interface whose driver stops is closed in the engine, with its links.
  - **The clock** is milliseconds since the process first asked, so it never goes backwards.
- **Not yet:**
  - the daemon itself: configuration, the keys file (D10), the control socket (D11) and the command line;
  - dialling again after a TCP connection closes (D28);
  - accepting connections in a loop. The caller accepts and adds each one;
  - relaying. `Node` runs routing without a transport ID, so relayed announces, whose budget `next_wake` doesn't count, never wait in it.
- **Revisit when:** several applications share one node (D11), or the driver's single task becomes the bottleneck.

### D34. The daemon

- **Choice:**
  - **Flags, not a file, for now.** `kounelid run` takes its settings as command-line flags:
    - `--data DIR`, required;
    - `--listen ADDR` (repeatable), off unless given (D12);
    - `--connect ADDR` (repeatable);
    - `--udp BIND,BROADCAST` (repeatable);
    - `--aspect NAME` (repeatable), the destinations to register.

    A configuration file needs `toml` and `serde`, which are approved for `xtask` only. Flags are enough for relays and testing until there is a reason to ask for them. Region settings arrive with RNode.
  - **Keys file (D10).** `keys` holds the 64 secret bytes: the X25519 key, then the Ed25519 key. The daemon, or an application that links `kounelid` in-process, passes the data directory.
    - **Creating.** The creator first takes an exclusive lock on `keys.lock` (mode 0600), opened without following a link or waiting on a FIFO, and refused unless it's a regular file. The system releases the lock if the process dies. Under the lock it looks for `keys` again, and loads the other process's keys if they appeared meanwhile; any error but "not found" stops creation. Otherwise new keys go to `keys.new`, created with `create_new` and mode 0600 in one step, then synced and renamed into place. Finally the directory is synced, and `keys.lock` is removed while still held; one left by a crash or an error is reused. A crash never leaves a short `keys` file, and a leftover `keys.new` is replaced. *(2026-11-20, Phase 2 item 11: was a hard link into place, which Android refuses in an app's data directory.)*
    - **Loading refuses:**
      - a data directory that another user owns, or that anyone else can write;
      - a symlink, or anything that isn't a regular file, checked before opening so a FIFO can't block the start;
      - a file the current user doesn't own, or that anyone else can read or write;
      - a file that changed between the check and the open (by device and inode);
      - a size other than 64 bytes.

      A read-only data directory with valid keys loads.
    - **The current user** is the owner of `/proc/self` where there is one, as on Linux. Elsewhere it is the owner of a probe file created and removed in the temporary directory. No `libc` dependency is needed.
  - **Listening and dialling in the library.** `Node::listen` and `Node::dial` run on the caller's runtime, so Ithrane can use them too.
    - `listen` binds only the address given and accepts in a loop. After an accept error it waits a second (D28), unless the error concerns only that connection, such as a client resetting before the accept.
    - `dial` connects, and connects again whenever the connection closes, waiting 1 s at first and doubling to at most 60 s. A connection that stays up for 60 s resets the wait.
    - Both stop when the node does, or when it is dropped. They hold only a weak handle to it.
    - When too many interfaces are waiting to be added, the new one is closed and counted, and the task carries on. A burst can't stop a listener. The daemon itself waits for room when it opens its own interfaces.
  - **No signal handling.** The node keeps nothing that a kill would lose; the keys file is written once. Handling signals needs Tokio's `signal` feature and its extra crate.
  - **Logs** go to standard error as plain lines, until `tracing` is approved.
- **Not yet:**
  - the control socket and the `status`, `send` and `subscribe` commands (D11), which come in their own change;
  - a configuration file;
  - region settings;
  - jitter on redialling;
  - IPv6 zone IDs in addresses;
  - data directories whose path isn't UTF-8.
- **Revisit when:** operators need a configuration file, or the control socket arrives.

### D35. Crypto versions aligned with Ithrane

- **Choice:** Kouneli's crypto crates move to the versions Ithrane uses, so an Ithrane node binary has one copy of each crate. Both repositories deny duplicate versions. Ithrane can't move up: its Ed25519 is `ed25519-zebra` 4, for ZIP 215 rules (Ithrane D-1), and that is built on `curve25519-dalek` 4.
  - **Versions:**
    - `ed25519-dalek` 2 and `x25519-dalek` 2, on `curve25519-dalek` 4;
    - `sha2` 0.10, `hmac` 0.12 and `hkdf` 0.12, on `digest` 0.10;
    - `aes` 0.8 and `cbc` 0.1, on `cipher` 0.4;
    - `getrandom` 0.2;
    - `rand_core` 0.6 where the curve crates need it.

    These are the long-established lines. The ones they replace were recent major releases.
  - **Features stay narrow:** no OS RNG and no `serde` in the curve crates, and no `getrandom` feature in `rand_core`. Kouneli draws randomness from `getrandom` itself, which matches Ithrane's graph.
  - **Lost: wiping inside the hash crates.** `digest` 0.10, `block-buffer` 0.10, `sha2` 0.10, `hmac` 0.12 and `hkdf` 0.12 can't wipe their state. Copies equivalent to secrets are left in freed stack memory on every call:
    - **Ed25519 signing:** the 32-byte seed in SHA-512's block buffer, and the hash prefix in the nonce hasher. With the prefix and one signature, the secret scalar follows.
    - **HMAC:** the key XORed with the pads and the pad midstates, on every token MAC and check. Each is equivalent to the MAC key.
    - **HKDF:** the X25519 shared secret and the pseudorandom key.

    Exploiting any of these needs a memory disclosure: a core dump, swap, or a memory-safety bug in foreign code. Kouneli's own buffers (`Zeroizing` key types, token keys, shared keys) and the dalek and AES key types are still wiped.

    **This departs from spec §9, "secrets use zeroizing types". The human accepted it on 2026-11-14** rather than force Ithrane to replace its consensus-critical verifier. Ithrane's `ed25519-zebra` uses the same `sha2` 0.10, so an Ithrane binary has this exposure either way. Someone who can read the leftovers can usually read the node's long-lived keys too. The one real loss is past link keys, through HKDF's leftovers. `docs/running-kounelid.md` tells operators to keep the node out of core dumps and swap, which covers both.
  - **Unchanged:** strict Ed25519 verification (D3) and the low-order X25519 check. Tests now also pin:
    - keys of order 8;
    - a key with x = 0 and the sign bit set;
    - a non-canonical R.
  - **Guards, since these crates are shared with Ithrane's binary:**
    - The allow list bans `ed25519-dalek`'s `legacy_compatibility` (which would accept S + L and break D3), `serde` in the curve crates, and `getrandom` in `rand_core`.
    - It also bans `curve25519-dalek` below 4.1.3, for RUSTSEC-2024-0344.
    - The workspace floors are `ed25519-dalek` 2.2, `x25519-dalek` 2.0.1 and `getrandom` 0.2.17.
    - Ithrane should carry the same bans, since Cargo merges features across a binary.
  - **New in the graph:** `generic-array` (with `version_check` at build time), and `zeroize_derive` at build time. Ithrane's graph already has both.
- **Revisited by D145 (2026-12-19):** an advisory did, so the versions are now D145's, which also lists what is still not wiped. One generation shared with Ithrane stays the rule.
- **Revisit when:** Ithrane can move to `curve25519-dalek` 5, or an advisory hits the older lines.

### D36. The control socket

- **Choice:**
  - **Where.** `kounelid run` listens on `DIR/control/socket`, a Unix socket. The `control` directory is created with mode 0700 and the socket set to 0600. The directory closes the window before the socket's mode is set, and there is no network port (D11).
  - **One daemon per directory.** The daemon holds a lock on `DIR/control/lock` (`flock`, through std) while it runs, and the operating system drops it if the process dies.
    - A second daemon that can't take the lock refuses to start, so two can't share an identity even if they start together.
    - Holding the lock, a daemon replaces a socket left by one that crashed, and removes its own when it stops.
  - **Path length.** A Unix socket path holds at most 103 bytes on every Unix we target. A data directory whose socket path would be longer stops the start with an error that says so.
  - **Who.** The daemon checks each connection's peer credentials and refuses any user but its own.
  - **Frames.** Each frame is a 2-byte big-endian length, then a body of at most 8 KiB whose first byte is its kind. That fits a status listing 64 listeners. A longer frame closes the connection. A send too large for a frame is refused by the client as too large.
    - Requests: `status`; `send`, holding the 16-byte destination, a class byte and the payload; `subscribe`, holding the aspect.
    - Answers: the status as text; `sent`; `subscribed`, with the destination; a `message`, with its class and payload; an `error`, as text.
  - **One request per connection.** `status` and `send` answer once and close. `subscribe` answers `subscribed`, then streams messages until either side closes or the node stops.
  - **Limits.**
    - At most 8 connections at once; one more is closed at once. Each connection's slot is returned however its task ends.
    - A client has 10 seconds to send its request.
    - Each answer may wait 30 seconds for the client to read it, so a subscriber that stops reading loses its connection rather than holding a slot.
    - The aspect's bounded stream drops by the §12 rule.
  - **Commands.** `kounelid status --data DIR`, `kounelid send --data DIR --to DEST --class CLASS TEXT`, and `kounelid subscribe --data DIR --aspect NAME`. Each command takes only its own flags. `--` marks the rest as the text.
  - **Printing untrusted payloads.** Anyone who knows a destination can send to it (D22), so `subscribe` never writes a payload raw. It prints `text "…"` with every control character escaped, or `hex …` for bytes that aren't UTF-8. That keeps escape sequences and fake lines off the terminal.
  - **Registration.** Subscribing registers the aspect, which stays registered and announced after the subscriber leaves, until announces stop for ended streams (D30). The daemon's user can register any aspect.
  - **Shared streams.** Subscribers to one aspect share its stream, as any two handles do (§12), so each message reaches one of them.
- **Not yet:** binary payloads on the command line (text only); delivery receipts; a JSON form for scripts.
- **Revisit when:** several applications share one node (D11), or tooling needs machine-readable status.

### D37. The simulator backend

- **Choice:**
  - **Real nodes, simulated wires.** `kouneli-sim`'s `SimNet` runs `kouneli-node` engines behind the real §12 `Kouneli`, over `kouneli-sim` links. The simulator therefore tests the same code `kounelid` runs; only time and the medium are simulated (D29).
  - **One clock.** Every node reads the simulation's clock, which moves only when the simulation advances it.
  - **Connections.** A connection between two nodes is a point-to-point interface on each, carried by two `kouneli-sim` links, one per direction. Each link has its own loss, delay, jitter and queue, so each direction is its own medium: full duplex, with no half-duplex radio. Connecting a pair twice gives them parallel interfaces. A connection that fails halfway closes the interface it opened.
  - **Packets must fit.** A link must carry a whole packet (500 bytes, the MTU), so `connect` refuses one that can't. A LoRa link carries 255 bytes; RNode splits a packet across two frames. That waits for RNode and for interfaces telling the engine their frame size, so LoRa links aren't simulated with nodes yet. *Nodes join a shared LoRa channel instead (D85).*
  - **Back-pressure.** A frame leaves a node only when its link has room, as from `kounelid`'s driver (D33). The rest wait in the engine's class queues, so priority and the queue limits work as they would on a real interface.
  - **Running.**
    - `settle` runs until no frame is waiting or in flight and no node has a link opening or a message waiting for its acknowledgement (`Engine::links_busy`). It follows deliveries and every node's timers, so retries happen when they fall due. It reports false if that took more than ten simulated minutes. Once settled, every send has been delivered, or dropped where a link gave up.
    - `run_for` runs for a stretch of simulated time, for lossy networks where links send again.
    - Each step hands out frames, delivers what is due, runs node timers that are due, then advances the clock to the next event.
  - **Seeds.** Node identities and every loss and jitter draw come from the simulation's seed, so a seed and its inputs give the same schedule. Nonces, link IDs and announce random hashes still come from the operating system (`kouneli-crypto` draws all randomness, D2). That changes bytes on the wire. In one case it could change order: two links on one interface whose timers fall due in the same millisecond are polled in link-ID order. The same-seed test compares arrivals, payloads and every link's statistics.
  - **Time.** Nodes see the simulation's clock in whole milliseconds, so a handshake over zero-delay links measures a round trip of zero.
- **Not yet:** shared media such as several radios on one LoRa channel, and collisions (added for radios by `Air`, D82; nodes on it are deferred in the table below). Transport nodes forward single packets since D39.
- **Revisit when:** LoRa capacity planning needs shared-channel collisions.

### D38. The vector runner

- **Choice:**
  - **Both backends, one interpreter.** `kounelid`'s `api_vectors` test reads every file under the shared vectors directory (Phase 0 item 13) and runs each case through one step interpreter against two harnesses (API-2):
    - **Simulator:** the simulator backend (D37), every pair of nodes joined by a lossless link, waiting with `settle`;
    - **Real nodes:** `kounelid` nodes on one Tokio runtime, every pair joined by a TCP connection on the loopback address.
  - **Destinations exist before sends.** A vector names a destination by node and aspect, and its first send to it expects success. Before the first step that names it, the harness registers the destination and waits until every other node knows a path to it (`Engine::knows_path`, `Node::knows_path`). The simulator settles, then asserts each path; real nodes poll for them. Discovery is an announce's business, not the vector's. The vectors README is to say so, so that every runner, Ithrane's included, does the same. A vector therefore can't name a destination it expects to be unreachable.
  - **Max means the sender's.** A payload of length `max` in an expectation is the length its matching send used, worked out from the sender's `max_payload`.
  - **Settling on real nodes.** A real harness settles when no node has a frame queued or a link busy, and the frames handed to interfaces across all nodes equal the frames taken from them (`Node::traffic`), two checks in a row. Each pair shares one point-to-point connection, so the totals match exactly when nothing is in flight. The second check gives a frame just received the chance to cause a reply. It fails the test after 10 seconds.
  - **Strict reading.** A key the README doesn't define, a case with no steps, or a stream capacity above the default fails the test. So a misspelling can't make a case skip what it meant to test.
  - **Where it lives.** In `kounelid`'s tests, which may use `kouneli-sim` (§3 lets any crate use the simulator in tests). The simulator may not depend on `kounelid`, and a harness fixture deletes `kounelid` to check that a missing crate is reported.
  - **Reading.** The files are read with `toml`, already approved for xtask and now for these tests too, by walking its values. No `serde` derive is needed.
  - **A case that doesn't parse fails the test**, as does an empty vector directory. Each case's name is printed as it runs, so a failure inside a harness names its case.
- **Not yet:** running the vectors from Ithrane's side, which Ithrane does with its own runner; vectors for link quality once a link is open, for receipts, and for errors other than `payload_too_large`.
- **Revisit when:** a vector needs loss or timing, which only the simulator can give exactly.

### D39. Forwarding single packets

- **Choice:**
  - **Who forwards.** Only a transport node, one configured with a transport ID (D21). Its transport ID is its identity hash. Whether the reference uses a separate transport identity is *observe*; nothing checks the ID but the node it names.
  - **What it forwards.** A single data packet whose transport ID names this node and whose destination isn't one of its own. It goes along the node's own path: to the next transport node, with that node's ID, or, when the destination is a neighbour, directly, with no transport ID and broadcast propagation. The hop count grows by one, and a packet that would pass 128 hops is dropped (spec §8). The payload and context byte are passed on untouched and never opened.
  - **What it drops.** Packets with no path, a path through a closed interface, or a path back through this node itself, which an unsigned announce copy can set up (D20) and would only loop. Link requests, link packets and proofs through this node are dropped too: they need a link table, which D42 adds.
  - **Once per packet.** The hashes of the last 16,384 packets forwarded are kept apart from the node's own duplicate cache (D30), so packets the node can't verify can never flush the cache that guards its own streams. The hash leaves out hops and the transport ID, so a copy that took another route is still a duplicate. About 160 seconds at one interface's full budget. A replay after that is forwarded again; the destination's own duplicate cache still drops it.
  - **Budget.** Each forwarded packet spends one of the arrival interface's 100 packets a second (D30), once the cheap checks pass and only if it will be queued, so one neighbour can't push unlimited traffic through the node. The budget is the same one that guards decryption, so a neighbour that forwards at the full rate leaves none for packets it sends to this node, and on a shared medium one peer can use up everyone's share. A separate forwarding budget comes with field data (*provisional*).
  - **Class.** The class byte is sealed, so a relay can't read it. Forwarded packets queue in `bulk`, behind every class of the relay's own traffic, and share `bulk` with it in arrival order. So a flood through a relay can never delay or refuse that node's own consensus or payments. The costs: a relay's own higher classes go ahead of traffic it carries for others, and forwarded packets can fill an interface's share of `bulk` (D33), so the relay's own `bulk` sends to that interface get `QueueFull` while it drains. A forwarded packet that finds no room is dropped and not remembered, so a later copy can still go.
  - **Waking for relays.** `Engine::next_wake` now includes the time a relayed announce's interface budget will cover it, measured from when frames were last taken, or the time it goes stale and is dropped if that is sooner. A relay that was already covered but whose interface had no room is left to the driver, which takes frames again when the interface has room. This avoids a wake time in the past that would spin a driver. `kounelid`'s driver retries soon while a relay is held like that (D40).
  - **Simulator.** `SimNet::add_transport_node` adds a transport node. `settle` also waits for relayed announces, so after it settles every node has heard every announce the relays will pass on (D37).
- **Not yet:**
  - **Forwarding links:** done in D42.
  - **Proofs:** a reverse table, so delivery proofs (D22) find their way back.
  - **Path requests:** a sender with no path has to wait for the next announce, at most 10 minutes (D30). Between neighbours, D44 adds them.
  - **Forwarding in a packet's own class,** which needs the class outside the sealed payload (Kouneli mode, spec §11) or reserved capacity per class (D9).
  - **Same-interface bounces:** on a point-to-point interface, a path that leads back out the arrival interface bounces once, until the duplicate cache stops it.
- **Revisit when:** the interop rig shows the reference's forwarding (hop counting, the transport identity, stripping the transport ID on the last hop), or field data shows relayed traffic starving.

### D40. Relaying from `kounelid`

- **Choice:**
  - **A flag, off by default.** `kounelid run --transport` makes the node a transport node (D39), with its identity hash as its transport ID. In-process users, such as Ithrane, ask for it with `Node::start_with` and `NodeOptions::default().transport(true)`. `NodeOptions` is non-exhaustive, so options can be added without breaking callers. A relay spends its bandwidth on others, so the operator chooses it. Ithrane's validator boxes and fixed relays will usually turn it on; phones won't.
  - **Held relays.** `Engine::relays_held` says when a relayed announce was ready the last time frames were taken but its interface had no room. `kounelid`'s driver then looks again after its 5 ms retry, as it does for any frame it holds. Otherwise the relay would wait for an unrelated event, possibly the 10-minute announce, and could go stale. Stale relays are dropped on every interface whenever frames are taken at a new time, so one held for an interface that never has room stops the polling once it is 10 minutes old. A slow interface on a busy relay may still keep the driver polling every 5 ms, as held frames already do (D33).
  - **Status.** `kounelid status` reports `transport on|off`, `forwarded_remembered` (the size of the forwarded cache, not a running total) and `relays_waiting`.
- **Not yet:**
  - A config file, so turning relaying on or off still means a restart (D34).
  - Separate inbound budgets for forwarding (D39).
  - `kouneli-iface` signalling when an interface has room again, so neither frames nor relays need polling.
- **Revisit when:** links cross relays, or operators need relaying limited to some interfaces.

### D41. The node runner gets its own crate

- **Choice:**
  - **`kouneli-runner`.** The node runner (D33, D34) moves out of `kounelid` into its own crate: `Node`, `NodeOptions`, `NetworkHandle`, the driver, listening and dialling, and the keys file (D10). Applications link it in-process (D11), and `kounelid` depends on it.
  - **`kounelid` stays the daemon.** It keeps the command line (D34), `run`, and the control socket and its commands (D36).
  - **`NodeWatch`.** The control socket used to reach into the runner's private state. It now holds a `NodeWatch` from `Node::watch`: the section 12 API, registration, the engine for status, the counters, and `unless_stopped`. Like the listening and dialling tasks, a watch doesn't keep the node running.
  - **The keys file goes with the runner.** An application that links Kouneli in-process needs the node's identity as much as the daemon does (D10). `keys::current_user`, the user check the control socket also uses, is public for that reason.
  - **The vector runner (D38) moved in a second change.** It runs real nodes, so it lives in `kouneli-runner`'s tests, and API-2 names it there. The harness counts a moved line twice, as a deletion and an addition, so moving everything at once would have exceeded the 5,000-line limit on a change.
  - **Budgets.** `kouneli-runner` gets 4,000 lines and `kounelid` drops from 5,000 to 3,500. After this change they use about 2,100 and 3,000; once the vector runner moves, about 2,800 and 2,300.
- **Why:**
  - **Ithrane compiles only what it uses.** No command-line parser, control socket or daemon code.
  - **Two crates with one job each,** so each has room for its next work (path requests and interface room signals in the runner; a config file in the daemon) without another budget raise.
  - **Timing.** Ithrane isn't wired to Kouneli yet, so moving the crate costs it nothing now.
- **Behaviour:** none changes. The code moved as it was, with history kept (`git mv`). The public API changes in three ways: `NodeWatch` is new, `keys::current_user` is public, and `NetworkHandle` no longer has the crate-private `backend()` the control socket used. A closure given to `inspect` must not call back into the node, which would deadlock on the engine's lock; the docs say so.
- **Ithrane:** depends on `kouneli-runner` instead of `kounelid` (its item 15).
- **Revisit when:** several applications share one node on a device. That means IPC from `kounelid` (D11), whose client may be a third crate.

### D42. Links across relays

- **Choice:**
  - **Links go anywhere a path goes.** D31's neighbours-only rule is lifted. The first send to any destination with a path starts a link. Beyond a hop, the request carries the path's next relay as its transport ID. A link remembers its interface and next relay, and is closed and started again when either changes, as before when its neighbour moved. *(Changed by D86: it is left, and closes once idle.)*
  - **Relays forward requests like single packets (D39),** with the same checks, budget, duplicate cache and `bulk` class, and record the link. The relay notes the link's ID, the interface back toward the initiator, the interface on toward the destination, and the destination.
  - **Packets cross between those two interfaces only.** A packet for a recorded link that arrives on one side goes out the other, one hop more, with its addressing otherwise untouched. There is no path lookup, so a link can't loop, and a packet arriving on any other interface is dropped.
  - **The proof opens the link at each relay (spec §8).** Until then only the proof crosses, and only from the destination's side. The relay checks the destination's signature over the link ID and the responder's key with `kouneli-link`'s `proves_link`, using the keys from the destination's announce, before it marks the link proven. Before that signature check, the proof spends the arrival interface's packet budget and the node-wide signature budget that announces use (D20), so forged proofs can't cost more CPU than forged announces. *Changed by D62: proofs have budgets of their own, and that property no longer holds.* Forged proofs, proofs from the initiator's side and data before the proof are dropped.
  - **Bounds (*provisional*):**
    - at most 1,024 relayed links, and at most 64 whose requests arrived on one interface. A TCP acceptor takes four connections from one IPv4 address or IPv6 /64, and eight from one /48 (D28, D119), each its own interface, so one host can hold at most a quarter of the table, or half with a whole /48;
    - a full table refuses new requests and never evicts, so a flood can't push out honest links;
    - an unproven link is forgotten after the handshake timeout (60 s);
    - a proven one is forgotten once it has carried nothing for as long as its ends allow before calling it stale (720 s);
    - closing either interface forgets it.
  - **A link that would turn back on its own interface isn't relayed.** If the destination's path leaves by the interface the request came in on, as on a relay with one radio, the two directions couldn't be told apart, so the request is dropped. The initiator's handshake times out, and it keeps sending single packets meanwhile.
  - **The responder needs no change.** It answers on the request's interface; relays carry the rest by the link's ID.
- **What these bounds don't stop:**
  - **Busy honest links keep their slots.** Idle links close after 6 minutes (D43), and the relay forgets them 12 minutes after their last packet other than the close, but links that keep carrying messages hold their entries. A busy hub's table can fill with honest links. New links through it are then refused and those senders keep using single packets, so delivery degrades but doesn't stop.
  - **A shared medium shares one quota.** Every neighbour on one UDP broadcast interface draws on that interface's 64, so one of them can take them all.
  - **Replayed proofs.** A proof has no freshness. Once the duplicate cache and the entry have expired, someone on the destination's side can replay an old request and its proof and hold a proven entry with the destination offline. Anyone can get a real proven entry anyway, so this costs only a slot.
  - **Racing a request.** A copy of a request that reaches the relay first on another interface takes the initiator's side, and the real link never opens. That needs a peer on the path that is faster than the initiator, and it only denies service.
  - **Airtime.** Links now open to every destination with a path, so their handshakes and 6-minute keepalives cross relays. Nodes on LoRa turn links off (D31); a node that leaves them on through a one-radio relay sends a request that is dropped each time a handshake times out.
- **Not yet:**
  - **Links over one radio,** where both sides are the same interface. Telling the directions apart needs hop counts, which wait for RNode and the interop rig.
  - **Delivery proofs for single packets,** which need a reverse table (D39).
  - **Reserved capacity for relayed link traffic.** It queues in `bulk`, like forwarded packets.
- **Revisit when:** the interop rig shows how the reference relays links, especially over one interface, or field data shows the table's limits are wrong.

### D43. Closing idle links

- **Choice:**
  - **The initiator closes a link it has sent nothing on for 6 minutes** (*provisional*), counted from when it started the link or last sent a message on it, and sends a close. The next send to that destination goes as a single packet and starts a new link, as the first did (D31).
  - **Before the first keepalive.** The idle time equals the time a link may stay quiet before the initiator sends a keepalive (D25). The keepalive's clock starts from the last packet heard. Once every message has been acknowledged, that is never earlier than the last message sent, so a link with nothing to carry closes instead of sending keepalives. That saves airtime and frees the relays' slots (D42). Reopening later costs a handshake of three packets; keeping a quiet link open would cost a keepalive and its answer every 6 minutes.
  - **No message is dropped.** A link with a message waiting for its acknowledgement isn't idle, so a node that wakes late, after sleeping, still sends the retry rather than closing the link. Once the message is acknowledged or its tries run out, an idle close already due happens at the next tick. On time, a message is acknowledged or its link fails within 5 minutes of the last send (five tries, waits of at most a minute, D24), before the idle close. *Changed by D148: on a link whose window has widened, a message can wait behind earlier ones for its retries, so this can take longer than 5 minutes. The link still isn't idle meanwhile, so no message is dropped.*
  - **The responder doesn't close idle links.** It waits for the close, or closes the link once it has heard nothing for 12 minutes (D25), as it did before.
  - **A close doesn't renew a relay's entry.** A relay passes the close on but doesn't count it as traffic, so its entry is forgotten 12 minutes after the link's last other packet rather than 12 minutes after the close. The relay can't authenticate a close, so it doesn't forget the link on one either: anyone could end others' links that way.
- **What it doesn't do:**
  - **Link quality reads `None` sooner.** `link_quality` reports only an open link this node started (D14, D31), so a peer the node has sent nothing to for 6 minutes now reads `None`, where a quiet link used to stay open on keepalives. Ithrane should treat `None` as unknown, not as gone.
  - **A sender with a message every few minutes keeps its link,** and so its relay slots, for as long as it sends.
  - **Junk renews a relay's entry.** After the proof a relay can't tell a link's real packets from forged ones with its ID, so a peer on the path can keep an entry alive. It could equally hold one with a real link of its own.
- **Revisit when:** Ithrane's traffic or field data shows links reopening often enough that the handshakes cost more than keepalives would, or relays filling with links that carry little.

### D44. Path requests between neighbours

- **Choice:**
  - **A send with no path asks for one.** When `send` returns `NoPath`, the node broadcasts a path request for that destination on every open interface, in the `control` class. `NoPath` still comes back at once, so the application retries as before, and a retry a moment later can succeed instead of waiting up to 10 minutes for the next announce. The backend's wake hook fires because a frame was queued, so the request goes out at once. A send to one of the node's own destinations asks nothing.
  - **The destination answers with the announce it last sent there.** A node that receives a request for one of its own destinations answers on the interface the request came in on with the announce it last sent for that destination on that interface, with context byte `0x0B` marking it as a path response (*observe*). The context isn't signed, so the answer verifies like any announce and goes through the same admission and replay rules (D20, D21).
  - **Why the latest, not a fresh one.** A neighbour charges each new announce against the destination's identity rate: 5 at once, then 1 a minute (D20). Fresh answers to a request every interval would use that up, and the destination's periodic announces would then be refused and never relayed. A neighbour that has heard the announce last sent on its interface takes a copy as a duplicate, which costs nothing there and needs no signature here. Only a node without it, such as the one asking, takes it as new. The node keeps one announce per destination for each open interface, and forgets an interface's when it closes.
  - **One announce per round.** The periodic announce and the announce at registration are now signed once and sent on every interface, rather than signed for each. An interface that opens still gets a fresh one, within a pace since D133, kept for that interface only: a neighbour that heard an earlier announce over a connection that has since closed would take a copy as a duplicate and keep its path through the closed interface. Keeping it for that interface alone means a peer that connects can't make the answers on other interfaces new to the neighbours there. Signing is driven by registration, the 10-minute round and interfaces opening, never by requests.
  - **Relays don't pass path responses on.** A path response answers one requester, so a transport node takes the path from it but doesn't rebroadcast it (*observe*). Setting or clearing `0x0B` on a copy gives an attacker nothing new: one with `0x0B` cleared is relayed under the D21 share like any announce. A copy that reaches a relay first with `0x0B` set, like one with its unsigned hops raised to 128, is recorded without being relayed; since D136 the first broadcast copy after it is relayed instead, so neither stops the announce at this node. A copy with its hops raised short of 128 still limits how far it goes (D136).
  - **Requests for others are ignored.** Only transport nodes will answer for destinations they know (see below).
  - **Wire format (*observe*):** a request is a data packet to the plain destination named `rnstransport.path.request`, whose address is the truncated hash of its name hash alone. Its payload is the destination wanted, then the requester's transport ID if it is a transport node, then a tag of 1 to 16 bytes; a payload over 32 bytes carries a transport ID. `kouneli-wire` reads a request only from a plain data packet to that destination with no transport ID and context 0, and refuses a payload with no tag or over 48 bytes. It doesn't check propagation, the context flag or hops, since requests are never forwarded. It has a fuzz target.
  - **Bounds (*provisional*):**
    - each destination is asked for at most once every 15 seconds;
    - each of the node's destinations is answered for at most once a minute on each interface, so whoever asks can make an interface carry at most one announce (about 190 bytes) a minute per destination, about 2% of a 1.2 kbps LoRa link;
    - requests are queued only while the interface's `control` queue holds fewer than 64 frames, a quarter of it, so they can't crowd out link handshakes and keepalives (D31). A destination with no interface to ask on isn't recorded, so the next send asks again;
    - both tables hold at most 1,024 entries (the D8 pending path request limit). Entries older than their interval make room; while all are younger, new ones are refused.
  - **No budget spent.** Requests aren't decrypted and answers aren't signed, so they don't draw on the interface's inbound budget (D30).
- **What it doesn't do:**
  - **Across relays.** A transport node doesn't answer from its path table or pass on requests it can't answer, so a sender beyond a relay still waits for the next announce. D45 adds answers from the path table.
  - **Move a path stuck on a closed interface.** A node that heard the destination's round on two interfaces keeps its path on the first. If that interface closes, the answer on the other is the same announce, a duplicate, so the path stays on the closed interface and sends get `NoPath` until the next round, up to 10 minutes. Letting the router forget paths and their seen announces when an interface closes would fix this; it changes the replay rule (D20), so it is its own change.
  - **Revive a path the requester has seen.** The router never brings back an expired path from a copy of an announce it has already seen (D20). A node whose path expired after 7 days, but which still remembers that announce, gets nothing from the answer and waits for the next announce. A node that restarted remembers nothing, so the answer gives it the path.
  - **Retries.** The node asks once per interval, and only when an application sends. A request lost on the way is asked again only when a send after the interval finds no path; an answer lost on the way is sent again only after a minute.
  - **Anyone can ask.** A request names no one and isn't signed, so any node can make the destination send its announce on an interface once a minute, outside the 2% announce share (D21), as the node's own announces are.
  - **Bandwidth on slow links.** An application sending to many unknown destinations can fill a slow interface's quarter of `control` with requests, about 51 bytes each.
- **Ithrane:** `NoPath` now means "no path yet; one has been asked for". Retrying the send after a few seconds is enough between neighbours.
- **Revisit when:** the interop rig shows the reference's request format, its response context and whether it rebroadcasts path responses, or relays start answering requests.

### D45. Relays answer path requests

- **Choice:**
  - **A transport node answers for destinations it has a path to.** A path request for a destination that isn't the node's own is answered on the interface it came in on with the relayed copy of the announce the path came from: one hop more, with this node's transport ID, marked as a path response (D44). The requester then sends through this node, which forwards as before (D39).
  - **Its own relayed copy.** Routing keeps, for each path, the copy of its announce that it rebroadcast, or would have: a path response sets a path without being rebroadcast, and is kept too. Neighbours that heard the rebroadcast take the answer as a duplicate, so answering spends none of the destination's announce rate there (D20). A shorter copy of the current announce moves the path but isn't kept: its hop count is unsigned, so passing it on would spread whatever hop count someone claimed, and the answer keeps the hops the node rebroadcast. A copy past the hop limit isn't kept, and an answer is given only when the kept copy is of the announce the path now comes from.
  - **Within the announce budget.** Answers queue with the relayed announces on their interface, within its 2% share (D21). Requests cost nothing to send, so answers take at most a quarter of the interface's relay queue (16 of 64), and the rest stays for the relays of verified, rate-limited announces. A relay of the same announce already queued there is left in place: it answers the request, and stays a normal relay that those who hear it pass on. A queued relay of an older announce for the destination is replaced by the answer.
  - **Not back along the path.** A request that arrives on the interface the path leaves by gets no answer: the requester is on the destination's side, and sending through this node would only bounce. On a one-radio relay, where both are the same interface, this means no answers; that waits with links over one radio (D42).
  - **Limits (*provisional*):** each destination is answered for at most once a minute on each interface, in a table of at most 1,024 kept apart from the node's answers for its own destinations (D44). An answer is recorded only once it is queued, so requests the node can't answer, or has no room to, fill nothing. Kept copies are bounded by the path table limit, least recently kept forgotten first: up to about 8 MB of announces on a transport node at the hard cap of 16,384. Copies for paths that have expired stay until pushed out, but are never answered with, since an answer needs a live path.
- **What it doesn't do:**
  - **Pass requests on.** A transport node with no path drops the request. D46 passes it on.
  - **Stop requests filling the answer share.** Anyone can keep an interface's quarter of the relay queue full of answers by asking for 16 known destinations a minute; on a slow link that delays answers to honest requests, though not relays.
  - **Interop.** The reference may delay its answers or answer only on some interfaces (*observe*).
- **Revisit when:** the interop rig shows how the reference's transport nodes answer, or relays need to pass requests on.

### D46. Relays pass path requests on

- **Choice:**
  - **A transport node with no path passes the request on.** A request for a destination that isn't the node's own, and that it has no path to on an open interface, goes out on every other open interface, one hop further. The destination and the tag stay the same, and the transport ID becomes this node's. A request past the 128-hop limit goes no further. A path through a closed interface counts as none, so the node passes the request on rather than answering with a route it can't forward on (this also tightens D45).
  - **The asker's interface waits.** The node records the interface the request came in on as waiting for that destination. When an announce later gives it a path, whether a path response from further on or an ordinary announce, it answers each waiting interface as in D45: with its relayed copy, within the announce budget and the quarter of the relay queue, at most once a minute per destination and interface, and never back along the path.
  - **Each request once.** The node remembers the destination and tag of each request it passed on or joined to a wait, for a minute. A copy that comes back, round a loop or by another route, is dropped, and adds no wait. A different request for a destination already waited on joins the wait and goes no further. A destination the node asked for itself within the 15-second interval (D44) isn't passed on, and the request isn't recorded as waiting; its sender asks again after the interval.
  - **Budget.** Each interface may have at most 30 requests a minute passed on, and the node at most 120 in all, so connecting afresh, with a new interface's budget, can't add up (*provisional*). A wait is started only for a request passed on within budget, so requests can't fill the table of waits faster than the budget allows.
  - **Queue share.** Passed-on requests are queued only while the interface's `control` queue holds fewer than 32 frames, half the share requests have (D44), so the node's own requests keep room.
  - **Bounds (*provisional*):** a wait lasts one request interval (15 s) from its first request; a requester that hears nothing asks again after it. At most 1,024 destinations wait at once, with at most 8 interfaces each, and at most 1,024 requests are remembered. Closing an interface removes it from every wait.
- **What it doesn't do:**
  - **Tell honest requests from junk.** Everyone behind a neighbour shares its 30 a minute, so one sender asking for 30 made-up destinations a minute, two relays away, uses up the budget at each relay along the way for everyone behind it. The node-wide 120 keeps the cost bounded, not fair.
  - **One-radio relays.** A request is never passed back out the interface it came in on, and the answer can't go back along the path, so a relay with a single radio neither passes on nor answers. That waits with links over one radio (D42).
  - **Airtime.** 30 requests a minute is about 270 bits a second on a slow link, a large share of a LoRa channel. No radio interface can open yet; RNode work must give requests an airtime share like announces have (D21).
  - **Answers to the original tag.** The answer is the relay's copy of the announce, not tied to the request's tag. A requester can't tell which of its requests was answered; it only gets a path.
  - **Interop.** The reference's transport nodes may pass requests on differently, for example only on some interface modes, with a different wait, or by keeping the original requester's transport ID (*observe*).
- **Revisit when:** the interop rig shows how the reference passes requests on, RNode needs an airtime share for them, or field data shows waits are too short for multi-hop answers.

### D47. Delivery proofs between neighbours

- **Choice:**
  - **Plumbing before the API.** Proofs go on the wire, and senders check and count them, but no application can see them yet: `SendReceipt` still means "accepted". Exposing deliveries is a §12 change for the human and Ithrane to approve, proposed separately. Ithrane confirms delivery end to end itself (D31), so nothing waits on it.
  - **A node proves deliveries only if set to.** `Engine::set_prove_deliveries`, off by default: each proof costs the receiver a signature and a packet back, about 115 bytes (83 since D52), and nothing reads them yet. *Changed by D61: on by default, as receipts now read them.* Set, the node signs a proof (D22) for each single packet that it hands to a stream, once, since duplicates are dropped before they open. A message for a destination with no stream gets none. A stream that is full may still drop the message under the §12 rule after it was proven. The proof goes back on the interface the packet came in on.
  - **In `bulk`, whatever the message's class.** The class byte is sealed by the sender, who can choose any, so a proof in the message's class would let anyone fill the receiver's `control` queue with proofs and crowd out its link handshakes. Proofs queue in `bulk`, like packets forwarded for others (D39). With no room there, nothing is signed; the message is delivered either way.
  - **Neighbours only, for now (lifted by D48).** Relays don't carry proofs back yet, so a node proves only packets that arrived with no hops, and a sender awaits proofs only of packets sent straight to the destination, not through a relay.
  - **Proof packets (*observe*; D52 makes them implicit).** A proof packet goes to a single destination that is the proven packet's hash cut to 16 bytes, with no transport ID and context 0, carrying the 96-byte proof. `kouneli-link` reads one only if its destination matches the hash it claims. The reference may send implicit proofs, the signature alone, and may address them differently; the interop rig will tell.
  - **Senders keep what they await.** Each single packet a node sends is recorded with its hash and the identity it was sealed for, keyed by where its proof will be addressed: at most 1,024, for 60 seconds each (*provisional*). Expired entries go at each send, and when full the oldest goes, so a node's own sends never block on it. Links don't use this: their messages have acknowledgements (D24).
  - **Checks before signatures.** A proof costs nothing unless it is addressed to a packet the node still awaits. Then it spends the interface's inbound budget (D30) and a signature check from the node-wide budget announces use (spec §8) before it is verified against the identity sealed for. *Changed by D62: proofs' own budgets.* A proof that doesn't verify leaves the packet awaited, so a forged proof can't cancel the real one, and lowers the interface's score as a failed announce does (spec §8). A proven packet is forgotten, so a second copy proves nothing more.
- **What it doesn't do:**
  - **Across relays.** A relay doesn't pass proofs back yet; that needs a reverse table of the packets it forwarded (D39). D48 adds it.
  - **Tell applications.** Only `Engine::deliveries_proven` and `Engine::receipts_waiting` count them.
  - **Proofs over links,** which have their own acknowledgements.
- **Revisit when:** §12 gains a delivery handle on `SendReceipt`, the interop rig shows the reference's proof packets, or relays carry proofs back (they do since D48).

### D48. Delivery proofs across relays

- **Choice:**
  - **A reverse table on each relay.** When a transport node forwards a single data packet that could be proven (context 0, not a link request, D39), it records the packet's hash, the identity of the destination it forwards to, the interface the packet came in on and the one it went out on, keyed like the sender's receipts by where the proof will be addressed. The packet hash leaves out hops, transport ID and propagation, so every relay on the path and the sender agree on it. The table lives in `kouneli-route` as `ReverseTable`; the engine checks proofs against it.
  - **Bounded per interface and in all.** At most 4,096 entries, at most 256 from packets that arrived on one interface, each for 60 seconds, as long as the sender waits (*provisional*). A full interface's share drops that interface's oldest entry, so a flood on one interface evicts only its own. A full table drops the oldest entry of the largest share, and among equal shares the one whose oldest entry is newest. Flooding interfaces churn their own shares fastest, so they pay before a quieter interface's older entries do. A TCP acceptor's four connections from one host hold at most a quarter. Recording never refuses a packet or holds up forwarding; it only drops an older entry.
  - **A relay verifies before it passes a proof back.** A proof that arrives on the interface the packet went out on, for a live entry, spends that interface's inbound budget (D30) and a signature check from the shared budget (spec §8; *changed by D62: proofs' own budgets*), and must verify against the destination's identity and the full hash. Only then does it go back out the packet's arrival interface, in `bulk` (D47), one hop further, and the entry is forgotten. A proof that fails leaves the entry for the real one and lowers the interface's score, as at the sender (D47); without the check, anyone on the destination's side who heard a packet could spend each relay's entry with junk. This matches how a relay checks link proofs (spec §8, D42).
  - **The neighbour-only rules go.** A receiver set to prove deliveries now proves a packet however many hops it crossed, and a sender awaits a proof of every single packet it sends, through relays or not.
  - **Proofs carry no transport ID.** Each relay finds its own entry from the proof's destination, so the proof needs no route; a relay that sees a proof it has no entry for drops it at no cost.
- **What it doesn't do:**
  - **Proofs around a moved path.** A proof comes back the way its packet went, even if the path changes meanwhile; an interface that closes takes its entries with it.
  - **Tell applications.** As in D47.
  - **Protect neighbours on a shared interface from each other.** The share is per interface, so on a shared radio or UDP interface one neighbour pushing through at the full budget can churn every neighbour's entries there, and their proofs are lost; the messages still arrive.
  - **Stop an overheard packet from being claimed (accepted).** On a shared medium, an attacker who hears a sender's packet can send a copy to the relay first on another interface. The relay forwards that copy and records its interface, drops the honest one as a duplicate (D39), and passes the proof to the attacker, who can withhold it. The message still arrives. Reverse paths learned from the first copy seen all share this.
- **Revisit when:** the interop rig shows how the reference's relays carry proofs, or field data shows 256 per interface is too few for a busy backbone link.

### D49. The interop rig

- **Choice:**
  - **The reference runs as its own program.** It runs only as a separate program, from a virtual environment in `target/interop/venv` that `interop/setup.sh` creates. The script installs exact versions by hash, wheels only, with no dependency resolution (ADR 0004). Python 3.12, because the pinned `cffi` wheels are built for it (and `pycparser` needs 3.11 or later).
  - **Kouneli's own driver.** `interop/reference_peer.py` uses only the reference's public API, as the manual describes it. It writes the reference's whole config: one interface on 127.0.0.1, a TCP client or a UDP socket, no shared instance, no transport, no LAN discovery. So a test never reaches the network or a radio.
  - **Rust tests drive both programs.** `crates/kounelid/tests/interop.rs` starts `kounelid` and the reference, and checks what each says it received. `interop_frames.rs` captures the frames and checks the sizes ADR 0004 records, and `interop_udp.rs` runs both over UDP. The tests are `#[ignore]`d, because `just check` can't assume the venv. They run with `KOUNELI_INTEROP_PYTHON` set, and they fail rather than skip if it's missing.
  - **Captures for facts.** `interop/frame_proxy.py` records every frame between the two in hex, to confirm ADR 0004's *observe* facts.
  - **COMPAT-1 waits for links and proofs.** The four tests cover announces, path requests and single packets both ways. COMPAT-1 also needs links, which fail until Kouneli takes the reference's signalling bytes. So its test list waits for that change. Links open and carry messages since D50, so the list follows them.
- **What it doesn't do:**
  - **Run in CI.** A nightly job is a harness change for the human.
  - **Relays and stamps.** Later tests cover them. Links over channels have tests since D51, and UDP has its own (`interop_udp`).
- **Revisit when:** the pin moves (new hashes and a rerun), or the suite (Phase 1 item 14) needs relays or UDP broadcast.

### D50. Link signalling bytes

- **Choice:**
  - **What they are.** The reference appends 3 signalling bytes to its link requests and proofs (ADR 0004, observed): a 3-bit mode, then a 21-bit MTU, big-endian (*inferred*). The rig saw mode 1 in both, with an MTU of 16,384 in a request and 500 in a proof.
  - **Kouneli takes them.** A request may be 64 or 67 bytes, and a proof 96 or 99. Any other length is still refused (§6).
  - **What Kouneli accepts in them.** Mode 1 only, the token format Kouneli speaks (§9), and an MTU of at least 500. Kouneli's links keep a 500-byte MTU (`LINK_MDU`, D23), so an MTU above 500 is only an offer Kouneli doesn't take up. A smaller one would make Kouneli's packets too big for the peer, so that link is refused.
  - **The link ID leaves them out.** It is the hash of the request without the signalling bytes. The rig confirmed this against the reference's own link ID. So the same keys with and without signalling name one link, and the D23 rule against replayed requests covers both forms.
  - **The proof's signature covers them.** It signs the link ID, the responder's X25519 key, the identity's Ed25519 key and then the signalling bytes. The rig confirmed this by checking a captured proof. So a relay or an attacker can't change the MTU a responder stated.
  - **Kouneli answers in kind.** A request with signalling gets a proof with Kouneli's own: mode 1, MTU 500 (`20 01 f4`). A request without gets a 96-byte proof, as before.
  - **Kouneli's own requests stay 64 bytes.** The reference takes them, and Kouneli offers nothing beyond 500 bytes. This leaves one less thing to verify.
  - **Relays check only the signature (D42).** A relay checks a proof's shape and that the destination signed it, signalling included. It doesn't judge the mode or MTU, which are for the ends, so two reference nodes can link through an Kouneli relay whatever they signal.
  - **One link, any signalling.** The packet hash covers the signalling bytes, but the link ID doesn't. So a request can be resent with other signalling bytes, under a new hash and the same ID.
    - A relay doesn't pass on a request for a link it already carries.
    - The responder answers such a variant with the stored proof and opens nothing, as for any replayed request (D23), within the interface's budget (D30).
- **What it doesn't do:**
  - **Link MTU discovery.** Links stay at 500 bytes.
  - **Other modes.** If the reference adds encryption modes, Kouneli refuses them until it supports them.
- **Revisit when:** the rig shows other modes or MTUs below 500, or Kouneli needs links above 500 bytes (for example on TCP, for chunked transfers).

### D51. Link keepalives with the reference

- **Choice: Kouneli keeps its own keepalives (D25), and doesn't answer the reference's yet.**
  - **What the rig showed (ADR 0004).** The reference asks with one unauthenticated byte, after about 205 round trips and at least 5 seconds. It closes a link about two intervals and 5 seconds after it last heard anything: 15 seconds on 127.0.0.1, about 34 at a 69 ms round trip. If the interval also stops at 360 seconds, links with round trips over about 1.75 seconds close after about 12 minutes. That last part is *inferred*: the rig saw no keepalive within 95 seconds at 1 and 3 seconds.
  - **What it costs.**
    - **Links the reference opens to Kouneli** close after that time unless messages flow.
    - **Links Kouneli opens to the reference** close the same way, because Kouneli's sealed keepalives come only after 6 minutes.
    - **What is lost: no more than D31 already allows.** Kouneli takes the reference's close packet (tested), so its next send goes as a single packet and opens a new link. The cost is a 3-packet handshake per send after a quiet spell on a fast link. Messages are lost as D31 says unacknowledged ones are when a link closes:
      - a message Kouneli sends while the reference closes is lost;
      - the close packet itself isn't acknowledged. If it's lost, on UDP or LoRa, Kouneli sends on a dead link until its five tries fail, and those messages are lost too.

      Ithrane confirms delivery end to end.
    - **On LoRa,** by the inferred interval, a round trip over about 1.45 seconds gives the reference longer than the 6 minutes Kouneli keeps an idle link (D43). Faster LoRa settings close sooner, as on a fast network.
  - **Why not adopt them now.**
    - **Unauthenticated traffic.** Answering the reference's clear asks, and sending them at its interval, adds a path in `kouneli-link` that answers unauthenticated packets.
    - **Activity.** Keeping D25's rule, that only authenticated packets count as activity, would still need care.
    - **No caller needs it.** Ithrane's nodes all run Kouneli, so no MVP traffic crosses a reference link long enough to matter.
- **Revisit when:** Kouneli nodes must keep links open with reference nodes on fast networks, for example a relay mesh mixing both.

### D52. Implicit delivery proofs

- **Choice:**
  - **What the rig showed (ADR 0004).** The reference proves a single packet with an implicit proof: its Ed25519 signature over the packet's full 32-byte hash, alone, in a proof packet to that hash cut to 16 bytes, context 0. The rig confirmed this by verifying a captured proof. It's the signature D22's explicit proof carries, without the 32-byte hash in front. On links, the reference acknowledges with explicit proofs (D24).
  - **Kouneli sends implicit proofs** for single packets (D47), as the reference does. They are 32 bytes smaller, which matters on LoRa. The reference takes them (tested), and took Kouneli's explicit ones too (observed once). Link acknowledgements stay explicit, as on the reference.
  - **Kouneli reads both forms.** A proof packet's payload may be 64 bytes (implicit) or 96 (explicit), and nothing else. A reference node can be set to send explicit proofs, and the parser stays strict either way (§6).
  - **What a proof is checked against.** The sender (D47) or relay (D48) already holds the full hash it awaits, keyed by the proof's destination. The signature is checked over that hash. An explicit proof must also claim that hash; one that claims another is forged, and is refused before any budget is spent, at a sender as at a relay (D48).
  - **The signature budget doesn't change.** An implicit proof costs the same check as an explicit one, within the same budgets (D47, D48).
  - **`kounelid` can prove deliveries.** `--prove-deliveries` turns on proving (off by default, D47), and `status` reports `deliveries_proven`. So the interop rig can check both directions.
- **What it doesn't do:**
  - **Tell applications.** As in D47.
- **Revisit when:** the reference changes its proof form, or an application needs proofs it can show a third party (they then need the hash and the packet; see the deferred §12 proposal).

### D53. Radio limits in `kouneli-iface`

- **Choice:**
  - **One implementation.** LoRa time on air and the duty-cycle limiter move from `kouneli-sim` to `kouneli-iface::radio`, which does no I/O. The RNode driver and the simulator share them (spec §2). `kouneli-sim` keeps its own types (`Ppm`, `SimInstant`) as thin adapters, so its RADIO-1 tests are unchanged. The limiter measures time as an offset from any fixed start, so a driver's monotonic clock fits as well as simulated time.
  - **Regions follow spec §7 and nothing beyond it.** A channel (its centre frequency and bandwidth) and a region give the rules: an airtime limit, if any, and whether encryption is allowed. The whole channel must lie inside the region's band. A channel no row of §7 covers is refused, so a radio can't open under rules the spec doesn't state.
    - **EU 863–870 MHz:** 10% an hour in 869.4–869.65 MHz, the one sub-band §7 names. Everywhere else, including a channel that crosses that sub-band's edge, 0.1%: §7 says "1% or 0.1%" for most sub-bands without saying which, so the stricter applies. This makes the usual 868.1 MHz channel 0.1%. *Verify*
    - **US 902–928 MHz:** 500 kHz channels only, with no limit (§7's digital-modulation row). §7's other row is for frequency hopping, which an RNode doesn't do, so a single narrower channel is refused. The limiter can still enforce a dwell limit when one is configured.
    - **Amateur:** any frequency, no airtime limit, and no encryption (CRYPTO-1). §7 gives amateur use only the encryption rule. The band and airtime are left to the licence holder, because amateur allocations differ by country and licence. This is a policy, not a spec row.
  - **Proposed to the human as a spec change:** 1% in EU 868.0–868.6 MHz; a US row for one channel narrower than 500 kHz, if the regulations allow it and under what limit; and the amateur policy above. Until then the code stays on the strict side.
  - **Not covered yet:** transmit power limits (such as §7's 500 mW at 869.4–869.65 MHz), and enforcement. Both come with the RNode driver, which applies the limit to every frame it sends and refuses encrypted packets on an amateur channel. *D64 adds the power limit and the gate the driver will use.*
- **What it doesn't do:**
  - **Other bands.** EU 433 MHz and other countries' bands aren't in spec §7, so they're refused.
- **Revisit when:** the regulations check (Left to the human) or a spec change corrects a value, or a deployment needs a region spec §7 doesn't list.
- **Amateur use (D80):** `kounelid` refuses the amateur region until a radio interface has a callsign and identifies itself; the library keeps the region, with the radio off.

### D54. Learning the RNode protocol by observation

- **Choice:**
  - **The human's choice.** The RNode host protocol's command bytes seem to be written down only in source code, which spec §4 rules out. So Kouneli observes the pinned reference driving a pseudo-terminal, then confirms the device's side on a real RNode, without transmitting (ADR 0005).
  - **The capture rig.** `interop/rnode_capture.py` gives the reference an `RNodeInterface` on a pty it opens itself, plays the device, and logs both directions. It takes no port, so it can't reach real hardware. It runs the reference from the interop venv, which already pins `pyserial`.
  - **Probing.** Where a reply is unknown, the rig tries candidates and watches what the reference does. That is how the detect reply was found, the only one of 256 single-byte replies that passed. Each probe runs against its own pty and config directory.
  - **What it found** is in ADR 0005: KISS framing; the detect exchange; commands `0x01` to `0x06` for frequency, bandwidth, TX power, spreading factor, coding rate and radio state, each of which the host wants answered (an echo passes); and packets as command `0x00` frames in both directions. The host sent a 483-byte packet whole, so the firmware splits. Everything about what a real device sends is marked for hardware.
- **What it doesn't do:**
  - **Speak for the device.** Unprompted reports, the answers to queries `0x50`, `0x48` and `0x49`, packet splitting and its airtime all wait for hardware.
  - **Run in CI.** It's a tool for learning facts. Their known answers go into the codec's tests.
- **Revisit when:** a real RNode is connected (the hardware step in ADR 0005), or the pin moves.

### D55. The RNode codec

- **Choice:**
  - **One framing decoder, two schemes.** `FrameDecoder` takes a `Framing`: HDLC for TCP (unchanged, D27) or KISS for RNode serial (ADR 0005). Both are strict and bounded and count what they drop. A KISS frame is a command byte and its data, so it may be one byte longer than the MTU and as short as one byte.
  - **`kouneli-iface::rnode` does no I/O.** It encodes Kouneli's commands (detect, the six settings) and its packets, and parses what the device sends:
    - the detect answer, which must be `0x46` or it's not an RNode;
    - a setting the device reports, at the exact length, with the radio state only 0 or 1;
    - a received packet of at most the MTU, left for the engine to parse;
    - anything else, named by its command byte and never acted on.
  - **Known answers** come from the reference's bytes in the ADR 0005 captures, including a real announce frame with both escapes. A fuzz target checks that the decoder stays bounded and gives the same frames however the stream is split. It also checks that every setting or packet that parses encodes back to the same bytes, which decode to the same frame.
- **What it doesn't do:**
  - **Send the reference's other detect queries** (`0x50`, `0x48`, `0x49`). Detection doesn't need them, and what they ask waits for hardware (ADR 0005).
  - **Negative transmit power.** `TxPower` is a byte from 0, as captured. Whether a device takes negative values waits for hardware.
  - **Turn a radio on.** The driver, which comes next, holds that back until ADR 0005's hardware facts are confirmed.
- **Revisit when:** hardware shows other frames, or the driver needs more commands.

### D56. The RNode session, radio off

- **Choice:**
  - **No I/O, like the codec.** `kouneli-iface::rnode::Session` takes bytes read and the time since the port opened, and returns bytes to write and events. The serial port, its blocking thread and the `serialport` crate come in the next change, after the dependency is approved. So the whole exchange is tested now against a fake device that answers as the ADR 0005 captures did.
  - **The region is checked first.** A channel the region refuses (D53, RADIO-1), or a frequency that doesn't fit the device's 32-bit setting, fails before anything is written. The session reports the region's rules for the driver to enforce later.
  - **The exchange.** The session waits 2 s after the port opens, as the reference does, then writes the detect request. On the `0x46` answer it writes radio state off, then frequency, bandwidth, TX power, spreading factor and coding rate, one at a time. Each waits for its echo: a report of the same setting, which must match exactly. A rounded frequency from a real device fails the session until hardware says what to accept (ADR 0005). A report of a different setting isn't taken as the echo, since what a device sends unprompted is for hardware to show.
  - **The radio is turned off first and never on.** ADR 0005 forbids turning a radio on until hardware confirms the device's side. Writing radio state off before any other setting means a radio left on, say by an earlier host, is off however the session ends, and isn't retuned while live.
  - **Failing.** No answer within 2 s of any command, a wrong detect answer, or a mismatched echo fails the session for good. An answer read after its deadline is too late, whether the caller reads or ticks first. The caller reopens the port to try again; the reference retries every 5 to 8 s. Frames the session doesn't act on, such as a packet before configuration, are named by their command byte. Malformed ones are counted.
  - **Received packets** are passed on only once the device is configured.
- **What it doesn't do:**
  - **Transmit.** Sending packets, applying the airtime limit to each, and refusing encrypted packets on an amateur channel (CRYPTO-1) come once the radio may be turned on.
  - **Check transmit power** against a region's limit. Spec §7 names one (500 mW at 869.4–869.65 MHz) that D53 doesn't model yet. *Resolved by D64.*
  - **Copy the reference's detection exactly.** The reference also writes commands `0x50`, `0x48` and `0x49` with its detect request, and waits about 0.2 s before the settings (ADR 0005). Neither was needed to pass detection against the captures; whether a real device needs them waits for hardware. The reference also turns the radio on last, not off first.
  - **Bandwidths the captures didn't use.** The session writes each bandwidth in hertz, rounded up (7.8125 kHz as 7,813). What the reference writes for those is unobserved.
- **Revisit when:** hardware confirms or corrects ADR 0005, which lets the radio be turned on.

### D57. The RNode serial port, through `nix`

- **Choice:**
  - **`nix` 0.30, not `serialport`.** The human chose it on 2026-11-17 from a trial resolved offline:
    - `serialport` 4.10 added about 12 crates on shipped platforms, under MPL, with macOS IOKit bindings. It also brought second major versions of `bitflags` and, on Linux, `syn` (through `unescaper` and `thiserror` 2), so `deny.toml` would need two duplicate exceptions.
    - `nix`, with only its `term` and `fs` features, adds three crates, all MIT: `nix`, `bitflags` 2 and the build-time `cfg_aliases`. There are no duplicates.
    - Kouneli opens the port itself in about 40 lines of safe code. It's Unix only, which covers Linux and macOS (spec §14). Android reaches an RNode through its own APIs, in Phase 2. It sits behind `kouneli-iface`'s `serial` feature, so builds that don't drive radios don't compile it.
  - **The port.** `open_port`:
    - opens the device without making it the controlling terminal;
    - opens without waiting for a carrier;
    - sets it raw (no echo, line editing, signals or newline mapping) at 115,200 baud, 8N1;
    - clears hardware and software flow control, which `cfmakeraw` leaves as another program set them, so a write can't wait on a CTS line the board doesn't drive;
    - makes a read return as soon as a byte arrives, or after 100 ms with none;
    - discards anything already buffered.
    - The speed is *Hardware:* a pty ignores it.
  - **The drive loop does no threading.** `drive` runs a `Session` over any `Read + Write` port with timed reads, until a stop time or until the session fails:
    - it ticks the session, reads, feeds what arrived, and writes what the session asks for;
    - interrupted or timed-out reads are retried, and any other error ends the run;
    - every byte each way and every event goes to the caller as a `Record` with its time, which is the hardware record ADR 0005 asks for. The bytes of a write that fails partway aren't recorded, and a read that finishes just after the stop time is recorded with its own time.
    - The blocking thread and the `Interface` queues come once the radio may be turned on. *Changed by D66: they come now, with the radio still off.*
  - **Tests without hardware.**
    - A fake port plays the device for the loop.
    - A pseudo-terminal shows that all 256 byte values pass unchanged both ways, that reads time out, and that flow control and other flags left on the port are cleared.
    - A pseudo-terminal also runs a whole session through `open_port` to a configured device.
  - **The probe tool.** `examples/rnode_probe.rs` is for the hardware session:
    - it detects a real RNode, turns its radio off, configures it, and listens for unprompted frames;
    - it then writes the reference's other detect queries (`0x50`, `0x48`, `0x49`) and listens again;
    - it prints every byte with its time;
    - nothing in it can turn the radio on (ADR 0005).
- **What it doesn't do:**
  - **Exclusive access.** Two programs could open the same port. Locking it needs `nix`'s `ioctl` feature, which wasn't approved.
  - **Time out writes.** A device that stops reading, such as a hung USB serial adapter, blocks a write past the stop time. The probe then needs Ctrl-C; the long-running driver will need a write timeout.
  - **Notice a device unplugged while listening.** A read then may return no bytes at once instead of timing out, so the loop spins until its stop time. Writes fail, which ends the run. The long-running driver needs a better signal.
  - **List ports.** The human names the port.
- **Revisit when:** the radio may be turned on (the driver thread and `Interface` come then), or hardware shows the port needs other settings.

### D58. Announce emission times

- **Why:** the interop rig found that the pinned reference reads the last 5 bytes of an announce's random hash as its emission time, Unix seconds, and takes a new announce for a destination only when that time is later than any it has seen (ADR 0004). Kouneli filled all 10 bytes at random, so a reference kept dropping its later announces, and kept an old path after Kouneli restarted or moved. Spec §8 and invariant ROUTE-2 now require the layout and increasing times.
- **Choice:**
  - **The time.** Each of the node's announces gets the later of its clock and one more than the last time it used, so times strictly increase when the clock is behind, unset or repeats a second. The engine has no clock of its own: the driver gives it the Unix time with each pass, and the engine keeps the difference from its own milliseconds.
  - **Past the largest time.** At 2^40 - 1, the largest 5 bytes hold, the node stops announcing rather than send a time that wraps round to an earlier one.
  - **Storing it.** A driver that keeps times across restarts gives the engine the last one it stored. From then on, when the engine uses a time past the one stored, it hands out no frames of any kind until the driver stores a later one, so no announce leaves before its time is safe. The hold lasts one write, since the driver stores before it takes frames.
  - **A reserve ahead.** The driver stores the time used plus 60 seconds (`EMISSION_RESERVE`), and writes again only once times pass that. Writes then come about once a minute at most, mostly with the periodic announce, however often interfaces open: before, every accepted connection cost two `fsync`s on the driver's thread, holding the engine's lock. A restart resumes at most a minute ahead of the clock, which peers don't mind, since they only compare. A node restarting over and over moves a minute ahead each time.
  - **The file.** `kouneli-runner` keeps the time in `emission-time` in the data directory, as a decimal number and a newline:
    - it is written to a pending file, synced, then renamed into place, so a crash leaves the old time or the new one;
    - a missing file means 0. As with the keys file, `kounelid` doesn't start, and the file isn't replaced, if it is a symlink or not a regular file, belongs to another user, can be written by others, or holds anything but a time. A time others could set to the largest would stop the node announcing.
    - While writes fail, frames wait, the driver tries again once a second, and `kounelid status` counts the failures as `emission_writes_failed`.
  - **Receiving.** An announce made no later than its destination's current path's is `Stale`: the path stays, whatever its hops, even if it has expired but hasn't been removed yet. Only a copy of the current path's own announce may shorten it (D21); a copy of any other announce already seen is a duplicate. Before, a relay's retry or an attacker's replay of an older announce, once seen, could move the path over fewer hops. Once a path is removed, any announce may start a new one, as before.
  - **Without a store, for now.** `kouneli-sim` and in-process nodes started with `Node::start` or `Node::start_with` keep no file. With a clock set, a restart in the same second as the last announce, or after the clock was stepped back, repeats or lowers the time until the next periodic announce; with none, times start again at 1. That falls short of spec §8's "across restarts". The human chose to make the store required for every node `kouneli-runner` starts, which changes the call Ithrane makes, so it waits for Ithrane's next planned change.
- **What it doesn't do:**
  - **Correct a clock that was ahead.** A node whose clock once ran ahead keeps counting on from the time it used, so its announces stay ahead of real time until the clock catches up. That is what keeps them taken.
  - **Order an expired path's replacements.** A removed path keeps no time, so a replay of an older announce that has left the duplicate cache can start a path again, as before.
  - **Match the reference on hops.** Whether the reference takes an older announce over fewer hops wasn't observed. Kouneli refuses it.
- **Revisit when:** the reference's handling of hops and of its relay limit is observed (ADR 0004, "Still to observe"), or a platform with no clock and no storage needs to announce.

### D59. Inbound budget shared between flows

- **Why:** Ithrane's state sync (its item 17d) asked for an inbound budget that a burst can't use to push out consensus. The 100 packets a second per interface (D30) was one counter, spent before decryption, so on a shared interface (behind a relay, on a shared medium, or under a flood aimed at a named victim) one sender's burst could take it all.
- **What can't work:**
  - A packet's class is sealed inside it, and a link acknowledges a message in `kouneli-link` before `kouneli-node` sees its class.
  - So a reserve for `consensus` after decryption could only drop packets already paid for, and link messages already acknowledged. The human chose per-flow shares instead.
- **Choice:**
  - **The total stays 100 a second per interface,** counted before any key work, so the CPU a peer can cost is unchanged. *Changed by D147: 1,000 on fast interfaces, under a node budget of 4,000 shared between them by the same claims.*
  - **Flows.** It is shared between flows, which a node can tell apart before opening:
    - each link the node holds or relays;
    - one anonymous flow for single packets to this node, link requests and proofs of its own packets;
    - one flow for packets forwarded for others and the proofs passed back for them.
  - **Claims.** When a second starts, each flow that asked last second, served or refused, claims what it asked for, up to a share: 100 over the number of those flows, and at least one. Flows that asked for nothing last second drop out, and after a gap of more than a second nothing is claimed. *Changed by D146: shares divide the budget less a tenth, which serves each flow's first two packets a second.*
  - **Serving.** A flow is served from its claim while the total is under 100. Past its claim, a flow is served, first come first served within the second, only while the total plus every claim not yet used stays under 100. A flow that first asks during a second has no claim, so it gets only capacity nobody claimed; it claims from the next second. *Changed by D146: past its claim, a flow is also served from the reserve for its first two packets a second, and otherwise only while the reserve fits too.*
  - **What that guarantees.** With 100 flows or fewer, the claims fit, so each flow gets its claim whoever comes first. A refused flow therefore gets up to its share the next second it asks, and a busy flow gets everything the others didn't ask for. With more than 100 flows, claims of one each are served first come first served until the total runs out.
  - **A packet counts in its flow before it is opened,** whether or not it opens.
  - **Bounds.** One interface tracks at most 2,048 flows; past that, new links share the anonymous flow. Unused claims are kept as a running sum, so a packet costs one lookup however many flows there are.
- **What it doesn't do:**
  - **Separate classes on one link.** A peer's own sync and consensus share its link, so the peer's pacing still matters.
  - **Give anonymous single packets a class reserve.** A sender chooses the class, so a reserve would only invite labels.
  - **Stop one sender holding many shares.** Each link is a flow, so a sender that holds many links on the interface holds many shares. The link tables bound this (256 waiting and 768 peer-started links at a responder, 64 relayed per interface), and opening a link spends the anonymous flow.
  - **Authenticate a flow.** A link's ID travels in clear, so a sender on the same interface can put junk in another link's flow and spend its share. Nothing can be checked before opening; links to the node's own peers over their own TCP connections aren't exposed.
  - **Protect opens.** Anyone can fill the anonymous flow with single packets, so link requests to this node, and proofs of its packets, can be refused during such a flood. Before, the same flood took the whole interface.
  - **Serve a flow at once after a quiet spell.** A link quiet for a second claims nothing, so in its first second back it gets only unclaimed capacity. Its retry gets its share a second later.
- **Revisit when:** Ithrane's measurements (its PR 17d-3) show consensus refused on a busy link, or radios need shares weighted by airtime.

### D60. Link retries in the class of the messages waiting on them

- **Why:** Ithrane's state sync (item 2 of its 17d requests) found that a link's retries went in `control`, ahead of `consensus` (D31). A burst of bulk or sync messages on a lossy link could then send its retries ahead of the node's consensus. D31 put them there because the link table didn't know which class a retry carries.
- **What reviews ruled out.** The first version also sent acknowledgements, and each retry, in its own message's class. Running it showed two failures:
  - **A starved bulk retry held up the payments behind it on the same link,** which the receiver delivers in order. The link then ran out of tries and closed, losing them.
  - **A bulk message's acknowledgement waited behind the receiver's own payments,** so the sender's link failed.

  A second version counted only the later messages still outstanding. A payment acknowledged ahead of the gap then dropped out of the count, and the first failure came back.
- **Choice:**
  - **`kouneli-link` tags packets.** A `LinkTable` may be given a classifier, a function that reads a tag from a message's bytes; `kouneli-link` still knows nothing of classes.
    - A message packet carries its message's tag.
    - A retry carries the highest tag, the lowest rank, of its message and every message sent after it, whether still outstanding or already acknowledged. The receiver delivers in order and acknowledges a message that arrives ahead of a gap, so the sender can't tell whether it is held; it assumes so. An untagged message counts as the highest, as the node queues it in `control`.
    - Handshake, RTT, acknowledgement, keepalive and close packets carry none, and neither does anything from a table with no classifier.
  - **`kouneli-node`'s classifier** reads an application message's class byte (D29), and gives `bulk` to anything else.
  - **Queueing.** The engine queues each link packet in the class its tag names, and untagged ones in `control`.
  - **So:**
    - a retry of a bulk or sync message stays in its class, behind consensus, unless something higher waits on it;
    - acknowledgements stay in `control`, so a link stays alive whatever this node is busy sending.
  - **Acknowledgements** are one per message packet received. That is already bounded by the receiver's inbound budget (D59), and they count against the budget of the node that receives them, the message's sender, in the link's flow.
  - **Retries stay capped as before:** at most 5 transmissions of a message (`MAX_TRIES`), waiting 2.5 round trips, doubling each time, between 0.5 and 60 seconds; then the link closes as unacknowledged. The window stays at 8 messages each way (`CHANNEL_WINDOW`).
- **What it doesn't do:**
  - **Count only tries that leave.** A retry counts when it is queued. If this node's own higher classes keep a lower-class retry from leaving, the link can run out of tries and close, losing its outstanding messages. Its first sends already wait the same way under strict priority (D9).
  - **Separate one link's classes on the receiving end.** They share the link's flow (D59).
- **Revisit when:** Ithrane's measurements show links closing under its own load, which would call for counting a try only once it leaves; or transfers (D32) need their own class.

### D61. Delivery status on send receipts, and a required emission-time store

- **Why:** Ithrane's state sync (item 3 of its 17d requests) asked for delivery status on `SendReceipt` (deferred in the table below), so it can move a request to another member before its own timeout. The human approved the §12 change. D58's decision to require an emission-time store for every node `kouneli-runner` starts was held for this change, so Ithrane adapts once.
- **Choice:**
  - **The API (§12).**
    - `SendReceipt` has `delivery()`, which never waits and is cheap to poll (one short lock and a copy), and `delivered().await`, which waits on any async runtime or none.
    - It starts `Pending` and changes once, to `Delivered` or `Unconfirmed`. Clones share the status.
    - `PartialEq` is gone. `SendReceipt::accepted()` stays for test backends, as a receipt nothing tracks, already `Unconfirmed`.
  - **Resolvers.** `SendReceipt::tracked()` returns a receipt and a `ReceiptResolver`. The node keeps the resolver until it knows. Dropping a resolver unresolved settles its receipt `Unconfirmed`, so every path that forgets a send settles it: the wait running out, the table filling, a link closing, or the node stopping.
  - **Single packets.**
    - The destination's signed proof (D47, D48) settles the receipt `Delivered`.
    - Each awaited packet has a wait: `Engine::set_proof_wait`, and `NodeOptions::proof_wait` in `kouneli-runner`, 10 seconds by default (was 60).
    - Expiry runs on each tick as well as on each send. The next expiry is in `next_wake`, so a receipt settles on time even when nothing else happens.
    - At most 1,024 wait, and when full the oldest goes, `Unconfirmed`.
  - **Proving.** Nodes prove the single packets they receive by default, as §12 now says. Each proof costs the receiver a signature and an 83-byte packet back in `bulk`, which lands in the sender's inbound budget. `NodeOptions::prove_deliveries(false)` turns it off. A sender can't ask for a proof per send: the receiver decides, and nothing on the wire carries a request.
  - **Link messages.**
    - `kouneli-link` reports each acknowledgement as `LinkEvent::Acknowledged(link, sequence)`. `LinkTable::next_sequence` gives the number a send will take.
    - The node keeps each message's resolver by link and sequence. The receiver acknowledges a message that arrives ahead of a gap and holds it until the gap fills, so an acknowledgement alone doesn't mean its application has it. A receipt is settled `Delivered` only once its message and every earlier one on the link are acknowledged, when the receiver has delivered them all in order. Forgetting the link, however it closes, settles the rest `Unconfirmed`.
    - At most the link window (8) waits per link, on at most the links the table holds.
  - **Stopping.** The engine outlives a stopped node's driver, so the driver gives up on every waiting receipt when it ends (shutdown, the node dropped, or a panic), settling them `Unconfirmed`.
  - **Waiting tasks.** Each `delivered()` future keeps one waker slot, replaced when polled again and freed when dropped, so a caller that rebuilds its futures leaves nothing behind.
  - **`kounelid`** proves by default; `--no-prove-deliveries` turns it off, and the old `--prove-deliveries` still parses.
  - **`kouneli-core`** re-exports `Delivery` and `ReceiptResolver`, so applications and test backends need not depend on `kouneli-types`.
  - **The store is required.** `Node::start(keys, inbound, store)` and `Node::start_with(keys, inbound, options, store)` take an `EmissionStore`, and `start_with_store` is gone. Tests give each node its own private directory.
- **What it doesn't do:**
  - **Say the application read it.** `Delivered` means the destination's node accepted the message for its application; a full stream may still drop it under the §12 rule. A link message to a destination with no stream is acknowledged, and dropped, while a single packet to one isn't proven. *Narrowed by D138: a single packet, group packet or transfer that a full stream drops as it arrives isn't reported `Delivered`.*
  - **Spare relays' verification.** A transport node verifies each proof it passes back (spec §8, D48) from the same budget announces use: 20 a second per interface and 100 per node. With proving on by default, a relay forwarding many single packets spends that budget on proofs, and its announces can wait. *Resolved by D62: proofs have budgets of their own.*
  - **Time from transmission.** The proof wait counts from the send call, not from when the packet leaves. On a slow radio, a queued packet plus the proof's way back can take longer than 10 seconds, so its receipt reads `Unconfirmed` though it arrived; `proof_wait` can be raised. Relays remember packets for 60 seconds, so a wait set above that gets no proof through a relay. *Resolved on 2026-11-20: the wait starts when the packet's frame leaves the engine's queue. A packet that never leaves, its frame lost with its interface or never reached, is unconfirmed after `QUEUE_WAIT_MAX`, 60 seconds from when it was queued (provisional).*
  - **Say it was lost.** `Unconfirmed` means no answer is coming. The message may have arrived, for example at a node that doesn't prove.
  - **Prove per send,** which needs a format change; Ithrane will measure the default's cost first.
  - **Track group sends,** which aren't supported yet.
- **Revisit when:** Ithrane's measurements show proofs costing too much under its budgets; relays need proofs on a budget of their own; radios need the wait counted from transmission; or group delivery (§11) arrives.

### D62. A verification budget for proofs

- **Why:** D61 turned proving on by default. A transport node verifies each link or delivery proof it passes back (spec §8, D48), and it verified them from the budget announces use: 20 signature checks a second per interface (40 in a burst) and 100 for the node. A relay forwarding many single packets, or anyone sending it proofs that fail, could spend that budget, and the relay's announces would wait, so its paths went stale.
- **Choice:**
  - **Budgets of their own.** Delivery proofs of the node's own single packets, delivery proofs a relay passes back, and link proofs a relay carries take signature checks from a budget alike in shape to announces': one per interface and one for the node, taken together or not at all, keyed only by interface (§8). Announces keep theirs untouched.
  - **Sizes:** 100 a second per interface, with a burst of 100, the same as an interface's inbound packets (D30), which every proof passes first; and 400 a second for the node, with a burst of 400. Both are *provisional*, set in `AdmissionConfig` as `verify_proofs_per_interface` and `verify_proofs_node`. Within a second the inbound budget is the tighter, but it starts afresh at each second while this bucket refills smoothly, so a second's worth of proofs just before a boundary can leave the next ones refused here after spending their inbound budget.
  - **A failed relayed link proof lowers the score,** as a failed delivery proof does (D48), which said the two matched; before, it was only dropped. The score is still only reported.
  - **CPU stays bounded, but higher.** D42 kept proofs within the announce budget so forged proofs couldn't cost more CPU than forged announces; this gives that up so they can't starve announces. At the caps a node checks up to 100 announces and 400 proofs a second, 600 in the first second with both bursts, five times the 100 before. Ed25519 verification takes about 50 µs on a desktop core, so 25 to 30 ms a second there, and several times that on the Pi-class boards a LoRa node runs on. On kounelid's TCP listener each connection is its own interface (D28), so four connections can take the node's whole proof budget. Proofs keep their cheap checks first: one addressed to nothing awaited costs no signature check, and an explicit proof claiming another hash fails before it spends any (D52).
- **What it doesn't do:**
  - **Share unused capacity.** A node checking few announces can't lend their budget to proofs, or the other way.
  - **Tell a forged proof from a real one before checking.** A flood of forged proofs addressed to awaited packets still takes checks real ones need, up to the proofs' budget; announces are no longer affected. A failed delivery proof leaves its relay's reverse entry for the real one (D48), so one forwarded packet lets a sender of forged proofs spend an interface's 100 checks a second for the entry's 60 seconds, and four such interfaces starve honest proofs node-wide, as five could starve the shared budget before.
  - **Budget the node's own links.** The proof answering a link this node started, and acknowledgements on its links, are checked inside `kouneli-link` with only the inbound budget before them (D30), as before this decision. Someone who hears a link request can send forged proofs to its link ID, up to an interface's 100 packets a second, each costing a check no signature budget counts. *Resolved by D63: they draw on the interface's proofs budget and a node budget of their own.*
- **Revisit when:** relays carry measured traffic, which would show whether 100 and 400 fit; RNode measures verification on the boards nodes run on; or the node's own link proofs and acknowledgements move onto these budgets.

### D63. A verification budget for the node's own links

- **Why:** D62 gave proofs budgets of their own, but two signature checks on the node's own links still had only the inbound budget (D30) in front of them: the proof answering a link the node started, and acknowledgements of the messages it sends on its links. Anyone who heard a link request, or a message and so its hash, could send forged copies to the link's ID, up to an interface's 100 packets a second, each costing an Ed25519 check that no signature budget counted.
- **Choice:**
  - **A check before the link sees it.** Before the engine hands a packet to its links, it asks `LinkTable::needs_signature_check`. If the packet would reach a signature check, it spends one after the inbound budget; with none left, the packet is dropped before its signature is checked.
  - **The interface's proofs budget, and a node budget of their own.** Per interface, own-link checks share the proofs budget (D62), 100 a second. For the node they have a budget of their own, `verify_own_links_node`, 400 a second with a burst of 400, four interfaces' worth as for proofs (*provisional*). Proofs passed back by a relay, which anyone can forge once a packet has been forwarded (D62), drain only the proofs' node budget, so they can't stall the node's own handshakes and acknowledgements. A flood of forged own-link proofs or acknowledgements on one interface takes at most a quarter of the own links' node budget, wherever the links it names are. *Changed by D147: one check of an acknowledgement naming a message's first transmission, on a link the node opened over a fast interface, spends no budget; the budgets are unchanged.*
  - **CPU.** The node can now be made to check up to 100 announces, 400 proofs and 400 own-link proofs or acknowledgements a second, 900 in all and 1,000 in the first second with every burst: nine times the 100 before D62, about 45 ms a second on a desktop core and several times that on Pi-class boards. Before, own-link checks were bounded only per interface, by the inbound budget, so a node with many interfaces could be made to check more. *Changed by D147: plus one check for each message the node sends on links it opened over fast interfaces, and up to 4,000 packets a second opened over those interfaces.*
  - **Cheap checks first, in `kouneli-link`.** Only two kinds of packet need a check. One is a proof addressed as the waiting link's proof, of the right shape. The other is an acknowledgement on an established link, of the right shape, that names a message still awaited. The table shares the addressing and shape checks with `handle`; the rest (the link waiting for its proof, the link being established, the message still awaited) mirrors what `handle` checks, and tests in `kouneli-link` pin each case. A new signature check added to `handle` must be added here too. Anything else, including a second copy of a proof once the link is open or an acknowledgement of nothing awaited, costs no check and no budget.
  - **`kouneli-link` stays free of `kouneli-route`.** The table answers a question; the engine holds the budget.
- **What it doesn't do:**
  - **Lower the score.** A forged link proof or acknowledgement fails as before, without lowering the interface's score, unlike a failed delivery proof or relayed link proof (D47, D48, D62). The score is only reported (spec §8), so this changes nothing yet; aligning them is left for when the score is used.
  - **Answering link requests.** A request for one of the node's destinations costs key agreement and a signature to answer, within the inbound budget only, as before (D25 bounds the table).
  - **Tell a forged proof from a real one before checking.** As in D62, a flood of forged proofs or acknowledgements takes checks the real ones need: on its interface, from the proofs budget the interface's links share with proofs passed back and the node's own delivery proofs, whatever their flows' shares of inbound packets (D59); and from the own links' node budget. Brief floods only delay: the real one gets through once the budget refills, and a message whose acknowledgement was refused is sent again. A sustained one can make a handshake time out, or close a link after its five tries (D24); forging needs a link request or message heard on the way, and its link ID.
  - **Check the arrival interface.** An acknowledgement or proof for a link is admitted on any interface, not only the link's. A link's own peer knows the hashes it can acknowledge, so four peers on four interfaces, such as four TCP connections from one host (D28), can still spend the own links' node budget for every link. *Resolved on 2026-11-20: such a proof or acknowledgement counts only on its link's interface, the way the link's packets travel (D42), and one arriving on another is dropped before it spends anything.*
- **Revisit when:** answering link requests shows up in measured CPU, or relays and their own links carry measured traffic (D62), which would show whether 400 fits.

### D64. The RNode transmit gate, radio still off

- **Why:** spec §7 says Kouneli MUST enforce each region's radio limits per interface, and MUST NOT send encrypted traffic on an interface configured for amateur use (RADIO-1, CRYPTO-1). D53 has the rules and D56 configures the device, but nothing yet decided what a configured RNode may send. Turning the radio on waits for hardware (ADR 0005), and the driver thread and `Interface` wait with it (D57). The decision of what may go out doesn't, so it comes first and is tested without a radio.
- **Choice:**
  - **`kouneli-iface::rnode::TransmitGate`, with no I/O.** It's built from the same `RnodeConfig` as the session. *Since D99 it lives in `kouneli-iface::radio`, built from the region's rules, an airtime model and the host link; `rnode` builds it from `RnodeConfig` and re-exports it.* The driver asks it before writing each packet; it answers with a slot, meaning when to send and for how long the radio is busy, or a refusal. A refused packet changes nothing.
  - **Amateur channels send only what isn't encrypted (CRYPTO-1).** Announces go out: they're signed, not encrypted. An announce carrying a ratchet key (its context flag) is refused, since it asks others to encrypt to it; that reading is the strict one. Packets to plain destinations go out, relayed or not, except link requests, whose only use is an encrypted link. Everything else to a single, group or link destination is refused, including proofs on links, so no link can be set up or used. A packet that doesn't parse, including an empty one, is refused, since the gate can't tell what it carries. ISM channels don't parse at all. The gate can't see ciphertext an application puts in a plain packet.
  - **Every frame is charged to the region's airtime limit (RADIO-1),** through D53's limiter, for longer than it can be on air. The charge runs from when the driver may write the frame until it must be over. It adds the longest the serial write takes (KISS framing at most doubles each byte, at 115,200 baud) and 50 ms for the device to start (*Hardware*, *provisional*) to its time on air. A frame that the port and the device delay by less than that is on air inside its charge, so uneven delays can't push any window over the limit, which charging the time on air alone wouldn't ensure. The limiter remembers at most 4,096 transmissions in a window (*provisional*) and refuses rather than forgets when full, so a band with room for more short frames than that sends at most 4,096 an hour.
  - **Frames queue,** one starting when the frame before must be over, since the radio sends one at a time, and never more than 30 s ahead (*provisional*); further back, a frame is refused. So a channel without a limit (US 915 MHz at 500 kHz) still holds a bounded backlog.
  - **Time on air.** A packet longer than one LoRa packet is split by the device into parts (ADR 0005), and how, including any header the device adds, is *Hardware*. The gate allows 4 bytes of header in every part (*provisional*, on the long side). So a 150-byte announce costs one 154-byte LoRa packet, and a 500-byte packet two, of 255 and 253 bytes. The preamble is taken as 20 symbols (*provisional*, on the long side), with D53's explicit header and CRC on. The device's real preamble is *Hardware* too.
  - **Transmit power.** Spec §7 allows up to 500 mW at 869.4–869.65 MHz. RNode takes whole dBm, and 27 dBm is 501 mW, so the limit there is 26 dBm. `RnodeConfig::rules` refuses a configuration above it, and the session and the gate both use it, so nothing is written to a device set too high. A channel that reaches into the band gets the limit too, the stricter rule as for its airtime. Elsewhere spec §7 names no power limit, and none is applied (D53's rule: nothing beyond the spec).
- **What it doesn't do:**
  - **Turn the radio on, or send.** The gate decides; the driver thread that writes packets comes after hardware (ADR 0005, D57). *Changed by D66: the driver writes packets now, with the radio off.*
  - **Power as radiated.** Regulations limit radiated power, which depends on the antenna. The limit applies to the power the device is set to.
  - **Tell the engine.** The node doesn't know an interface refuses encryption, so it may still try to send there, and the gate drops it. Telling the engine, so it routes encrypted traffic elsewhere, waits for the driver. *Resolved by D65.*
  - **Learn the real split.** Part sizes, the device's header, its preamble and its delay wait for hardware; the allowances then become measured figures. A device that waits longer than 50 ms to start, say for a busy channel, breaks the bound; the driver will need to learn when frames really went out.
  - **Keep the airtime history across restarts.** The limiter lives in the gate, and the gate in one process for one opening of the port. Reopening the port with a new gate, restarting `kounelid`, or a second program on the same port (D57) each start with a full budget. The driver should keep one gate for the life of the interface on a monotonic clock. *Partly resolved by D67: reopening the port within a process keeps it; a restart or a second program still doesn't.*
- **Revisit when:** hardware confirms how the device splits packets and its preamble (ADR 0005), or the driver thread arrives.

### D65. Interfaces that refuse encryption, in the engine

- **Why:** D64's gate drops encrypted packets on an amateur channel, but the engine didn't know an interface refused them. So the node's own sends there were accepted and then lost at the gate, and a relay passed on encrypted packets for others only to have them dropped below it. Spec §7 says Kouneli MUST NOT enable encrypted traffic on such an interface, which is the node's job as much as the driver's.
- **Choice:**
  - **One classification.** `kouneli_wire::Flags::carries_encryption` says whether a packet carries, sets up or announces encrypted traffic, and both the RNode gate (D64) and the engine use it. The rules are D64's: announces without a ratchet key and packets to plain destinations other than link requests are clear; everything else is not.
  - **`Engine::set_encryption_allowed(interface, false)`** marks an open interface, and returns false, changing nothing, for one that isn't open. Closing the interface forgets the mark, so a driver sets it after each open and before it takes or hands the engine any frame. In between, only the node's own announces, which carry no ratchet, are queued.
  - **Refused where frames pass.** The outbound queues refuse a frame that carries encryption for a marked interface, whoever queued it: the node's own sends and link packets, proofs, packets forwarded for others, and relayed links and their proofs. Marking an interface also drops what is already queued for it. Announces the router relays or sends in answer to a path request don't pass through those queues, so the same test is applied as each leaves, and one with a ratchet key is dropped there. A frame that doesn't parse counts as encrypted. Each refusal is counted (`Engine::encrypted_refused`).
  - **No work toward a reply that couldn't leave.** On a marked interface, the node signs no delivery proof, answers no link request (no key work), and passes back no proof (no signature check). A relay forwards nothing to a marked interface, forwards no link request whose proof would come back on one, and carries no relayed link's packets to one, all before spending any budget. Each of these counts as a refusal.
  - **The node's own sends say why.** A send whose path leaves by a marked interface returns `SendError::NotPermitted` ("no allowed interface can carry it", §12), before a link or a single packet is tried, so nothing is started there. An open link on it carries nothing more; its retries and keepalives are refused, and it goes stale.
- **What it doesn't do:**
  - **Find another way.** The path table keeps one path per destination and knows nothing of marks, so a destination whose path runs through a marked interface is refused, even if another interface could reach it. Hop counts are unsigned, so anyone on the amateur channel can relay an announce with fewer hops and pull a destination's path there; sends to it are then refused as not permitted until a better path replaces it. Before D65 such sends were lost at the gate instead.
  - **Refuse to receive.** Encrypted packets arriving on a marked interface are opened and delivered as usual; spec §7 forbids sending them, and nothing is sent back.
  - **Mark interfaces from configuration.** No driver opens an amateur interface yet; the RNode driver will mark one from its region (`RadioRules::encryption`).
- **Revisit when:** the RNode driver arrives, or paths can be chosen among interfaces, which would let the node's own traffic avoid marked ones. *Paths now prefer interfaces that allow encryption (D74), which closes "find another way" when an announce arrives on one, and stops a path being pulled onto a marked interface.*

### D66. The RNode driver, radio still off

- **Why:** D57 left the driver thread and the `Interface` until the radio may be turned on, which waits for a hardware session (ADR 0005). That session is some way off, and the driver doesn't need the radio to be built and tested: a pseudo-terminal plays the device as the ADR 0005 captures did. Built now, the hardware session goes straight from confirming facts to measuring (Phase 1 item 15), and only turning the radio on remains.
- **Choice:**
  - **`kouneli_iface::rnode::start(id, port, config)`** takes any blocking `Read + Write` port whose reads time out, such as `open_port`'s serial port, and returns the same `Interface` as TCP and UDP: bounded queues each way and counters. It checks the configuration first: a channel or transmit power the region refuses fails with `InvalidInput` before anything is written or any thread starts.
  - **A thread of its own** (ADR 0003: the protocol crates use no runtime, and the port blocks). Each turn it runs the session's timers, makes one read, which must wait for bytes (`open_port`'s wait 100 ms, D57), acts on what arrived, and sends. Received packets go up the interface once the device is configured; ones the device passes on before then are dropped.
  - **Written when the radio is free, and charged from then.** Packets to send wait in the interface's queue until the device is configured. Afterwards a packet is taken from the queue only once the gate says the radio is free, admitted at that moment and written at once, so its airtime charge (D64) starts when it is really written. Waiting for its slot after admitting it could have written it up to a read's wait late, past the margin D64 charges. A packet that can't be encoded, such as an empty one, or that the gate refuses, is dropped before anything is charged and counted in the new `refused_radio` stat. Between frames the radio may then sit idle for up to a read's wait.
  - **The radio is never turned on.** The session writes radio state off first and nothing writes it on (D56), so a real device configured this way sends nothing. Turning it on is a single step left for after the hardware session.
  - **Stopping.** The thread stops when the interface is dropped (its queue closes), the session fails, the port fails to read or write, or the port hangs up; the interface then reads as closed. An unplugged USB serial device's reads return nothing at once (D57), so 50 empty reads in a row that each return within 5 ms count as a hangup, rather than spinning a core. A device that never answers closes the interface after detection times out, about 4 s after it starts.
  - **`InterfaceKind::Rnode`.** A shared medium (D21), with the MTU of the other kinds: the device splits a packet longer than one LoRa packet (ADR 0005). Its announce budget assumes 300 bits a second unless configured (*provisional*), about LoRa's slowest usual setting.
  - **`Interface::encryption_allowed`** is false on a channel the region keeps free of encryption (amateur use), so the runner can mark the node's interface (D65).
- **What it doesn't do:**
  - **Reopen.** A closed interface stays closed; reopening the port with a new gate, and so a fresh airtime history (D64), is the runner's.
  - **Say why it closed.** The session's error or the port's is dropped; the interface only reads as closed. Nor does the driver keep the hardware record `drive` gives (D57); the probe tool keeps that.
  - **Time out writes** (D57). A device that stops reading blocks a write, and the thread with it, until it reads again.
  - **Wire it into the runner or `kounelid`.** Opening an RNode from configuration, its bitrate from the LoRa settings, and marking the engine's interface come next. *The runner's part is D67.*
- **Revisit when:** hardware confirms ADR 0005, which turns the radio on, or the runner opens RNodes.

### D67. RNodes in the runner

- **Why:** D66's driver runs an RNode behind an `Interface`, but nothing opened one for a node: the runner didn't know the interface's bitrate or that it may refuse encryption, and a closed port wasn't reopened. A reopened port also started a fresh airtime budget (D64).
- **Choice:**
  - **`kouneli_iface::rnode::Rnode`** holds a configuration, checked once, with one transmit gate and one clock for every time its port is opened. `Rnode::start(id, port)` starts the driver as D66's `start` does, sharing that gate, so a port reopened after a hangup keeps the airtime it already used. The plain `start` makes a fresh `Rnode` each time.
  - **Interfaces carry their bitrate.** `Interface::bitrate_bps` is the kind's default, or for an RNode the raw bit rate of its LoRa settings, and the runner opens the node's interface with it, so the announce budget (D21) fits the radio.
  - **Marked before any frame leaves.** When the runner opens an interface that may not carry encryption, it marks the node's interface (D65) in the same step, holding the engine, before the driver takes a frame. Only the node's own announces, which carry no ratchet, are queued by then.
  - **`Node::open_rnode(rnode, open)`** opens the port with `open` on Tokio's blocking pool, starts the RNode on it, and hands the node the interface. When the interface closes, or the port won't open, it tries again, waiting as TCP dialling does: from a second, doubling to a minute, back to a second after an interface that held for a minute. It stops with the node, though an `open` already running on the blocking pool runs to its end, so `open` must return promptly, as opening a serial port does. `Node::open_rnode_at(rnode, path)` opens a serial port (Unix), behind a `serial` feature of the runner that forwards to `kouneli-iface`'s and that only `kounelid` turns on, so an application linking the runner, such as Ithrane, doesn't link `nix` (ADR 0003, D57).
  - **A poisoned gate stops every start.** If a thread ever panicked while holding the shared gate, every later start of the RNode stops at its first send, and the runner keeps reopening it: failing closed keeps RADIO-1. Nothing under the lock can panic today.
- **What it doesn't do:**
  - **Keep airtime across restarts.** A new process starts with a full budget; persisting the history waits until the radio is on and measured.
  - **Tell anyone why it reopened.** Each closing and reopening is silent, as for TCP.
  - **Give `kounelid` flags.** The daemon's options for an RNode come next. *Done by D68.*
- **Revisit when:** the radio is turned on (ADR 0005), or a node needs several RNodes to share one channel's budget.

### D68. RNode flags for `kounelid`

- **Why:** D67 lets the runner open an RNode; the daemon needs a way to say which port and how the radio is set.
- **Choice:**
  - **`--rnode PORT` and six settings,** each given once: `--region` (`eu868`, `us915` or `amateur`), `--frequency` in hertz, `--bandwidth` in hertz (one of LoRa's ten, or within 1% of one, so the usual rounded values such as 7800 work), `--spreading-factor` (7 to 12, D53), `--coding-rate` (the `x` in 4/x, 5 to 8) and `--tx-power` in whole dBm. With `--rnode`, every setting must be given: they decide what is legal to transmit, so none has a default. A setting without `--rnode` is refused too, so a mistake shows.
  - **The region's rules are checked twice before anything starts:** while parsing, and again at the top of `start`, before the keys file, the node or any interface is opened. A channel or power the region refuses (D53, D64) stops `kounelid` with an error naming the rule.
  - **One RNode** for now, opened with `Node::open_rnode_at` (D67): the daemon logs the port and frequency and that the radio is off, and keeps trying to open the port while it runs.
  - **`ArgsError`** gains `RnodeNeeds` and `NoRnode` (a setting missing, or given alone) and `Refused` (the region's error), and moves to a file of its own.
  - **The log** names every setting as taken and whether the channel keeps encryption out, and warns once at start if the port doesn't exist; later failures to open it are silent (D67).
- **What it doesn't do:**
  - **Several RNodes,** or a configuration file. One radio is what Phase 1 needs.
  - **Report the RNode in `status`.** The interface counts as one of the node's; its own counters wait for the control socket to list interfaces.
  - **Settle amateur use.** `--region amateur` takes any frequency with no airtime or power limit, D53's policy, still proposed to the human as a spec change.
  - **Know how the device reads a bandwidth.** The device is sent `Bandwidth::hz`, rounded up (7,813 for 7.8 kHz); whether it takes that as the intended bandwidth is for the hardware session (ADR 0005).
- **Revisit when:** a node needs more than one radio, or the radio is turned on (ADR 0005).
- **Amateur use (D80):** `kounelid` refuses the amateur region until a radio interface has a callsign and identifies itself; the library keeps the region, with the radio off.

### D69. Phase 1 closes without real radios

- **Why:** most testing, Ithrane's devnet included, will run over Wi-Fi for a while, and real RNodes aren't at hand. Phase 1's gate (spec §16) asked for real-radio measurements, which would hold Phase 1 open on hardware that isn't needed to test the rest.
- **Choice (the human's, 2026-11-18):**
  - **The gate is interop with the pinned reference** (COMPAT-1), with every invariant naming a passing test. Both hold.
  - **Real-radio measurements move to before Phase 3's field test,** which needs LoRa anyway (spec §15, §16). They are published as soon as they exist, since Ithrane's design depends on them.
  - **The RNode is built, with the radio off.** The transmit gate, the driver, the runner's reopening and `kounelid`'s flags are in (D64–D68). Turning the radio on is one step, after real hardware confirms ADR 0005's facts; the measurements follow.
  - **Moved with them:** the two relay behaviours ADR 0004 still lists to observe (Phase 1 item 5), which the passing interop suite doesn't need.
  - **`check-arch` for third-party crates** moves to when Phase 2 adds `kouneli-ffi` and its dependencies. ADR 0003's boundary holds today without it: on 2026-11-18 no protocol crate depended on Tokio, and `kouneli-core` and `kouneli-node` took only its `sync` feature.
- **What it doesn't do:**
  - **Settle the radio's open questions.** The amateur policy (D53, D68), §7's EU 868.0–868.6 MHz value and a US narrow channel stay with the human, due before anything transmits.
  - **Finish items 2 and 3.** The licence review stays due before a public release, and dependency approvals are made as crates arrive.
- **Revisit when:** RNodes are at hand, or Phase 3 starts.

### D70. Weighted shares for priority classes

- **Why:** D9 sends the classes in strict priority, so under sustained `consensus` load `sync` and `bulk` never send, and Ithrane's catch-up rides on `sync`. Spec §11 said higher classes "keep reserved capacity under load", which the per-class queues already gave them; what was missing is a reserve that keeps lower classes moving (D9's reading, Phase 2 item 5).
- **Choice (the human's, 2026-11-19):**
  - **`control` is strict.** It is always sent first, uncapped: link handshakes, acknowledgements and keepalives keep every other class moving, and the node makes them itself, in proportion to its links.
  - **The other classes share each interface's sending by weight,** in bytes, which tracks airtime on a radio: `consensus` 8, `payment` 4, `sync` 2, `bulk` 1. With all four waiting that is about 53%, 27%, 13% and 7%; `consensus` against `sync` alone gets 80%. A class with nothing waiting leaves its share to the others, so an idle link behaves as before.
  - **The scheduler is credit by priority, per interface,** over the existing per-class queues. Each class has byte credit; the highest class whose credit covers its next frame sends it. When none can, every class is refilled by its weight times one largest packet, so under sustained load each class sends its weighted share per round. A class with nothing waiting banks at most one round's credit, so a vote arriving in an idle `consensus` goes at once instead of waiting for a lower class to spend its credit. An interface with nothing weighted left forgets its credit, so after an idle spell the next burst starts a fresh round, highest class first, rather than from credit left long ago. Plain deficit round robin, first tried, kept a lower class sending through the rest of its turn: on a radio that could hold a vote for seconds. Under load a vote may still wait for the rest of a round once `consensus` has spent its share, which is what the share means. The node's own announces stay ahead of all classes. Relayed announces keep their 2% cap (D21), as before: they go only when no class has a frame ready, so sustained load holds them back.
  - **Packets forwarded for others** queue in `bulk` (D39), so under load they get a part of `bulk`'s 7%, shared in order with the node's own `bulk`, delivery proofs (D47) and `bulk` link packets, instead of none.
  - **Spec and invariants.** §11 states the rule and the weights (the human's patch). PRIO-1 still holds: no higher class is starved by a lower one. A new PRIO-2 states each busy class's share of the bytes the classes other than `control` send, since `control` is strict and uncapped, and `control`'s precedence; it lands with its tests, in the scheduler's change (Phase 2 item 6).
- **What it doesn't do:**
  - **Change the inbound streams.** They already drop the lowest class first and yield higher classes first (§12).
  - **Weigh across interfaces.** Each interface shares its own sending; the queues' per-interface cap (D33) still keeps one slow interface from filling a class's queue.
  - **Tune per deployment.** The weights are the spec's; changing them is a spec change, informed by Ithrane's measured mix of votes, transactions and sync.
- **Revisit when:** Ithrane measures its traffic mix under load, or LoRa airtime (Phase 3) shows the shares need to differ by interface.

### D71. Phase 2's Bluetooth is phone to phone, between Kouneli nodes

- **Why:** spec §16's Phase 2 gate ran "the Phase 1 interop suite … over Bluetooth". The interop suite tests against the pinned reference, which would have to speak the same Bluetooth transport. The Bluetooth the reference speaks is RNode over Bluetooth, which is a radio, and D69 moved the radio to before Phase 3. Spec §7 lists Bluetooth LE phone to phone for Phase 2.
- **Choice (the human's, 2026-11-19):**
  - **The gate's Bluetooth is BLE phone to phone, tested Kouneli to Kouneli.**
  - **Interop with the reference runs from the phone over TCP and UDP.**
  - **Spec §16 says so** (the human's patch), and names PRIO-2 beside PRIO-1.
- **What it doesn't do:** choose how Bluetooth reaches Rust (Phase 2 item 3), or bring RNode over Bluetooth forward. That stays with the radio.
- **Revisit when:** the reference gains a phone-to-phone Bluetooth interface that the interop suite could use.

### D72. UniFFI's generator is approved in the graph, for xtask only

- **Why:** ADR 0006 needs UniFFI's crates approved (Phase 2 item 4). The bindings run UniFFI's runtime; the Kotlin and Swift are written by its generator, which brings 19 more crates. The generator could be a host tool, installed at the same version like cargo-deny, or approved in the dependency graph.
- **Choice (the human's, 2026-11-20):**
  - **The generator is in the graph,** as `cargo xtask bindgen` behind xtask's `bindgen` feature. Its output ships in the app, so cargo-deny checks its licences and advisories, and `Cargo.lock` keeps it at the bindings' UniFFI version. It calls `uniffi_bindgen` directly, so UniFFI's command-line tool and clap stay out.
  - **Its crates are approved "xtask only",** so `check-release-deps` keeps them out of shipped crates.
  - **`basic-toml` is accepted though unmaintained** (RUSTSEC-2026-0374). askama uses it at compile time to read its own config, inside the generator only.
  - **`check-release-deps` resolves each shipped crate on its own,** with all its features and without following proc macros, as the crate builds alone. Resolving the whole workspace at once merged xtask's features into `kouneli-ffi`'s graph.
  - **`check-arch` gains rules for third-party crates (D69):** Tokio's runtime only in `kouneli-iface`, `kouneli-runner` and `kounelid`, with `kouneli-core` on `sync` alone; UniFFI only in `kouneli-ffi`; `nix` only in `kouneli-iface`; the crypto crates only in `kouneli-crypto`.
- **What it doesn't do:** add UniFFI to `kouneli-ffi` (item 7), or write a `just` recipe for the Android build.
- **Revisit when:** `uniffi_bindgen` or askama drops `basic-toml`, or a new UniFFI release is reviewed.

### D73. Relaying switches on and off while the node runs

- **Why:** spec §14 makes Android a client, and a relay while charging (Phase 2 item 10). Relaying was fixed when the node started (`NodeOptions::transport`), so following the charger meant restarting the node.
- **Choice:**
  - **The app decides; the node obeys.** `Engine::set_transport`, `Node::set_transport`, `NodeThread::set_transport` and `KouneliNode.setRelaying` switch it at any time. Whether the phone is charging is the app's to know. The transport ID stays the node's identity hash.
  - **Switching off stops everything relayed at once.** The router drops the announces queued for rebroadcast, and the engine forgets the links relayed through it and the packets whose proofs it would pass back (D42, D48). Their endpoints notice as they would a relay that went away.
  - **Switching off keeps what the node knows.** Paths, and the copies kept to answer path requests with (D45), stay and expire as usual. Interfaces keep their announce budgets, so switching back on grants no fresh burst.
- **What it doesn't do:** read the battery, or relay less rather than not at all.
- **Revisit when:** phones show that a charger flickering on and off costs too much, which would call for a delay before switching off.

### D74. Paths prefer interfaces that allow encryption

- **Why:** D65 left two gaps. The path table keeps one path per destination and knew nothing of interfaces that refuse encryption, so a destination whose path ran through one was refused (`NotPermitted`) even if another interface could reach it. And hop counts are unsigned, so anyone on an amateur channel could relay an announce with fewer hops and pull a destination's path there.
- **Choice:**
  - **Still one path per destination, ranked by interface before hops.** The router knows which interfaces refuse encryption (`Router::set_encryption_allowed`, called by `Engine::set_encryption_allowed`). An announce on such an interface ranks below the current path on one that allows encryption, and above it the other way round. Otherwise the rules are as before.
  - **A refusing interface never takes a live path from one that allows encryption.** A copy of the current announce there is a duplicate, whatever its hops, and a later announce is kept, not used, until the better path expires.
  - **A path on a refusing interface moves off it.** A copy of the current announce on an interface that allows encryption moves it, as a shorter copy does (D21): the expiry stays, nothing is rebroadcast, and no rate is charged. A later announce there replaces it, whatever its hops.
  - **ROUTE-2 holds.** An announce made no later than the current path's still never replaces it, on any interface.
  - **Marks are bounded and forgotten.** At most the interface limit are kept, and closing an interface forgets its mark.
- **What it doesn't do:**
  - **Keep a second path.** A destination heard only on refusing interfaces stays there until an announce arrives elsewhere; destinations announce again, and a path request brings one sooner.
  - **Rank anything else,** such as bitrate or the interface's score.
- **Revisit when:** a destination needs paths on several interfaces at once, such as for failover, or the RNode driver marks real interfaces.

### D75. Wi-Fi HaLow and long-range Wi-Fi are measured before Phase 3's field test

- **Why:** spec §7 lists Wi-Fi HaLow and long-range Wi-Fi for Phase 2, as validator backhaul for Ithrane zones. They carry IP, so Kouneli's TCP and UDP interfaces already run over them; what's left is measuring real links (Phase 2 item 12). No such hardware is at hand, and §16's Phase 2 gate doesn't ask for it.
- **Choice (the human's, 2026-11-20):**
  - **Item 12 moves to before Phase 3's field test,** with the real-radio measurements D69 moved there. The field test is where Ithrane's zones first use the backhaul.
  - **The measurements:** bitrate and round trip on a real link, delivery-proof times, each priority class's throughput under load, and whether UDP broadcast crosses the bridge. Fixes follow what they show, such as the bitrate the announce budget assumes (D21).
- **What it doesn't do:**
  - **Change spec §7.** No new interface is needed: the links are IP, and TCP and UDP shipped in Phase 1.
  - **Change Phase 2's gate.** Bluetooth LE between two phones is still needed before Phase 2 closes.
- **Revisit when:** HaLow or long-range Wi-Fi hardware is at hand, or the field test is planned.

### D76. Group delivery (ADR 0011)

- **Why:** Phase 3 item 1. Ithrane's committees of 4 to 21 validators get proposals, TCs and forwarded transactions, and handle each member's result on their own (Ithrane D-19). On LoRa at 1% duty cycle, one copy per member carries only a couple of proposals an hour.
- **Choice (the human's, 2026-11-21):**
  - **Groups are defined by their members' destinations** (`define_group`, `forget_group`). The id, `group_id(members)`, is the same on every node, and a changed list is a new group. At most 64 members a group and 16 groups a node.
  - **`send_group` tries every member, and the receipt holds each member's result.** It fails as a whole only when the node is closed, the group is unknown (`SendError::UnknownGroup`), or the payload is too large for some member.
  - **In stages.** One copy per member first, in `kouneli-core`, with no wire change. Then one transmission to the members who hear the sender directly on LoRa, before the field test. Relays forwarding toward members only if zones span hops.
- **What it doesn't do:** sign membership lists, which first leave the node in stage 2, or settle transmit slots, which wait for collisions in the simulator.
- **Revisit when:** stage 2's ADR is written, or the field test shows how far a zone spans.

### D77. Store-and-forward, held by the sender's node first (ADR 0012)

- **Why:** Phase 3 item 2, and the gate's "delivery to a node that was out of range". A path lasts days, so a recipient that has gone usually still has one and a send ends `Unconfirmed`; single packets carry no sender, so relays can't cap storage per sender. Ithrane's phones come and go, mostly talking to zone boxes that stay up, and its messages are idempotent.
- **Choice (the human's, 2026-11-21):**
  - **The application asks per message:** `send_with(to, class, payload, &SendOptions)`, with `SendOptions::new().hold(duration)`. `send` is unchanged, so consensus traffic is never held.
  - **Stage 1: the sender's node holds the message** and sends it again, encrypted afresh, when the recipient appears, until its proof or its link's acknowledgement, or the hold ends. At most 7 days, 16 attempts spaced by a doubling proof wait, 32 held messages per destination and 512 a node (`SendError::HoldFull` past them). Not kept across restarts; a held message may arrive more than once.
  - **Stage 2: custody at store nodes,** only if two ends that are never up together need it, after Kouneli mode (Phase 3 item 3).
  - **Relays don't hold packets they can't forward:** they would hold the wrong ones.
- **What it doesn't do:** fix stale paths for ordinary sends when a node moves (Phase 3 item 14), or keep held messages across restarts.
- **Revisit when:** the field test shows how soon returning phones are heard, or Ithrane needs phone to phone.

### D78. Kouneli mode: messages between Kouneli nodes, found from announces (ADR 0013)

- **Why:** Phase 3 item 3. The later stages of D76 and D77 need messages between Kouneli nodes: group keys and proofs, custody hand-offs. §11 said extensions are negotiated per peer, but not how.
- **Choice (the human's, 2026-11-21):**
  - **Kouneli mode is messages in ordinary packets,** sent to each node's `ami.node` destination, so reference relays carry them. No native wire format (§4).
  - **Peers learn it from app data:** 7 bytes at the start of every announce's app data, `0x00`, `ami`, a version and 16 capability bits. The newest announce from an identity decides, so emission times increase per identity for nodes that offer it (§8).
  - **`ami.node` is announced every 6 hours,** not when an interface opens, and freshly signed in answer to a path request. Reference transport nodes in their default mode don't pass on requests for destinations they don't know.
  - **A message that changes state proves its sender.** Replay state and signature checks are bounded; messages never reach application streams.
  - **Nothing ships until the first capability does;** each later stage claims its bit.
- **What it doesn't do:** define any capability, or settle ratchets, which flag their presence outside the signature and so must keep a relay from hiding the field.
- **Revisit when:** the first capability ships, or the pin moves to a reference that changes how it reads app data.

### D79. The browser gateway: an Kouneli node in the browser (ADR 0014)

- **Why:** Phase 3 item 4. §1 asks for "one Rust core" in browsers, and §12 for the same API everywhere; a thin client would decrypt at the gateway and offer a second API.
- **Choice (the human's, 2026-11-21):**
  - **A browser runs an Kouneli node:** the engine in WebAssembly, the §12 API for Rust and JavaScript, its own identity. Its one interface is a WebSocket to a gateway node, one packet per binary message.
  - **The gateway** is an `kounelid` listener: off by default, loopback unless configured, TLS by a web server in front, origins checked, 16 connections by default and 32 at most with shared budgets, pings every 30 s and a 600 s idle close. It relays, and relays browsers' announces onto IP interfaces but not radio ones.
  - **Browser keys** last for the page, or are kept in IndexedDB with strict durability, persistent storage and one tab at a time.
  - **Two new crates,** `kouneli-ws` and `kouneli-wasm`, whose §3 rows land with them; the rules both drivers apply move into `kouneli-node` first.
- **What it doesn't do:** approve the dependencies (Phase 3 item 6), or settle whether kept browser keys are safe enough for Ithrane's light client.
- **Revisit when:** the WebAssembly build is tried, or the reference's access-point mode is observed.

### D80. Serial and packet radio: KISS, amateur only with identification (ADR 0015)

- **Why:** Phase 3 item 5. §7 lists KISS gear for Phase 3; amateur licences generally require station identification, which no Kouneli radio sends, and forbid encryption, so no §12 message crosses an amateur interface.
- **Choice (the human's, 2026-11-21):**
  - **The RNode's gate, port and channel become radio-neutral first** (an airtime model, a configured baud rate, widths in hertz), with the RNode's tests unchanged.
  - **A KISS interface in `kouneli-iface`,** over serial or a software TNC's TCP port: data frames on port 0, TNC settings and READY flow control as the reference uses, full duplex off, frames of the full MTU, airtime from the bit rate with room for bit stuffing. Licence-free gear first.
  - **Amateur use needs a callsign and identification** before the first transmission, on an interval and at the end, for every radio (§7). Until then `kounelid` refuses it.
  - **`kouneli-iface`'s budget is 8,000 lines.**
- **What it doesn't do:** AX.25 framing, which waits for item 8 or an interop need; or settle the regulations, which are item 8's.
- **Revisit when:** item 8 answers the amateur questions, or a deployment needs AX.25 or ISM rows §7 lacks.

### D81. Phase 3's dependencies: SHA-1 and the browser bindings, no WebSocket library

- **Why:** Phase 3 item 6. ADR 0014's gateway and browser node need a WebSocket server, SHA-1 for its handshake, randomness in a browser, and JavaScript bindings. Tried on 2026-11-21 in a throwaway worktree with skeleton `kouneli-ws` and `kouneli-wasm` crates, against cargo-deny, `check-arch` and `check-release-deps`.
- **Choice (the human's, 2026-11-21):**
  - **No WebSocket library.** Every `tungstenite` release takes `rand` with its defaults, which turns on `rand_core`'s OS RNG, which the deny policy bans for the crypto crates and Ithrane's binary (D35); from 0.26.2 it is `rand` 0.9 and a third `getrandom` too. `kouneli-ws` writes the server side itself: a strict, bounded parser for the upgrade request and a frame codec, with a fuzz target.
  - **Approved, each pinned to its major version:**
    - `sha1` 0.10, in `kouneli-crypto` only, for the handshake's accept key. Not protocol crypto.
    - For the browser node, in `kouneli-wasm` only and for `wasm32` only: `wasm-bindgen` 0.2 (with `-macro`, `-macro-support` and `-shared`), `wasm-bindgen-futures` 0.4, `js-sys` 0.3, `web-sys` 0.3 with only the Web APIs it uses, and what they bring: `bumpalo`, `rustversion`, `futures-core`, `futures-task`, `futures-util` and `slab`.
    - `getrandom`'s `js` feature, in `kouneli-crypto` for `wasm32` only.
  - **`check-arch` places them:** Tokio may be used in `kouneli-ws`; `sha1` only in `kouneli-crypto`; the four browser crates only in `kouneli-wasm`.
  - **The trial:** advisories, licences and sources pass; no second version of any crate; `Cargo.lock` is unchanged until the crates use them.
- **What it doesn't do:** add the crates or wire the features; each lands with the work that needs it.
- **Revisit when:** a WebSocket library appears that the deny policy takes, or `wasm-bindgen` moves to a new major version.

### D82. A shared LoRa channel in the simulator, with collisions

- **Why:** Phase 3 item 11. ADR 0011's stage 2 (one transmission to a group's neighbours) is to be measured against stage 1 (a copy per member), and transmit slots need collisions to mean anything. `kouneli-sim`'s `Channel` joins exactly two radios, so a frame to eight neighbours took eight transmissions, and overlapping frames were all heard (D37's "not yet").
- **Choice:**
  - **`Air`, a shared channel.** Every radio on it uses the same modem settings. One transmission reaches every radio in range of the sender. `Channel`, `Link` and `SimNet` are unchanged.
  - **Collisions.** Two frames that overlap at a receiver are both lost, with no capture effect, so collisions are overstated rather than hidden. A radio that is transmitting misses whatever reaches it meanwhile, and stops hearing what it was receiving when it starts.
  - **Causal, so idle gaps are used.** A radio starts when its frame is next and its access rule allows, judged from what is on the air at that moment. It never waits for a frame still queued at another radio, as a `Radio` on a `Channel` does.
  - **The access rule is a setting,** because what the RNode firmware does before transmitting is unconfirmed (item 16):
    - `Aloha` starts at once;
    - `ListenFirst { slot, max_backoff_slots }` starts only if it senses nothing on the air. Otherwise it waits until what it senses ends, plus 0 to `max_backoff_slots` slots drawn from the seed, and listens again. Sensing is instant but can't hear a frame starting at the same instant, so radios that become ready together still collide. A radio doesn't back off when the channel is already clear.
  - **Range** is set per pair and holds both ways, with a loss probability standing for fading. A faded frame still occupies its receiver and still collides. No propagation delay.
  - **Bounded:** at most 64 radios (`MAX_RADIOS`), one frame on the air per radio, and each radio's transmit queue and inbox have the capacities it was given. Refusals, drops and losses are counted per radio. A frame the duty-cycle limit refuses is dropped when it would have started, and the radio's next frame tries at once, so a burst over budget empties straight away.
  - **Backlogs go back to back.** A radio with several frames queued sends them with no gap between, so a listening neighbour keeps waiting until the backlog is gone, backoff or not.
  - **Deterministic:** loss and backoff are drawn from the channel's seed, so a seed and its inputs give the same schedule.
- **What it doesn't do:** carry nodes. `SimNet`'s nodes still talk over point-to-point links, because a 500-byte packet needs two LoRa frames and nothing splits it yet (D37). Item 9's committee tests over LoRa need that next. *D85 adds nodes.* It also doesn't model capture, asymmetric links, or partial overlap that a receiver survives.
- **Revisit when:** item 16 shows what the RNode does before transmitting, or measurements show capture matters at the distances the field test uses.

### D83. A later announce replaces a live path, whatever its hops

- **Why:** Phase 3 item 14. Under D20 a destination's newer announce over more hops was `Kept` while its old path lived: not used, not rebroadcast, and marked seen. So when a node moved:
  - sends followed its dead path for up to the path's expiry, 7 days by default;
  - every relay holding the old path stopped the new announce, so nodes beyond them never heard it;
  - a shorter copy of that newer announce arriving after it counted as a duplicate, so even a node that hadn't moved could keep a path from an older announce until it expired.
- **Alternatives:**
  - **Mark a path unresponsive when a send over it goes unproven, and only then let a longer one replace it,** as the reference does. Only a node that sends and waits for proofs notices, so relays would still hold the old path and stop the new announce, unless they too tracked proofs.
  - **Newest wins,** chosen by the human on 2026-11-22.
- **Choice:**
  - **A later announce replaces the path whatever its hops,** and is rebroadcast by transport nodes as any replacing announce is. Copies of it over fewer hops then shorten the path (D21), so the path settles on the shortest route the newest announce took.
  - **ROUTE-2 holds:** an announce made no later than the current path's never replaces it.
  - **D74 holds:** an interface that refuses encryption never takes a live path from one that allows it. `Kept` now means only that, and a kept announce isn't recorded as seen, so its copy on an interface that allows encryption can still take the path. It releases no held messages either: a held message is sent along the path, never on an interface that refuses encryption.
  - **Replays as before (D20):** a copy of an announce already seen never refreshes or revives a path.
  - **Admission as before:** a replacement is charged to its identity's rate (§13).
- **What it costs:**
  - After each new announce, the path may sit on a longer route until a shorter copy arrives, or until the next announce if none does.
  - A transport node rebroadcasts each newer announce it takes, where before it dropped those over more hops. The announce budget still caps the airtime.
  - **Links churn on two routes.** For a destination reached over a long fast route and a short slow one, the long copy of each new announce tends to arrive first, so the path moves there and back within seconds. A send in that window closes the node's link to it and starts one on the long route, and the next send after the path shortens closes that one too: a handshake per announce interval, on LoRa if that is the short route. Before, the path stayed where it was but was never refreshed. *D86 leaves the link up instead.*
  - **Relays pass on the first copy only,** as before (D21). A relay that hears the long copy first passes on its higher hop count, so nodes beyond it may pick a route that is truly longer until the next announce. A first copy marked as a path response, or already at the hop limit, isn't relayed at all, and the copies after it are shortenings or duplicates, so that relay passes on nothing for that announce. The path-response mark isn't signed, so anyone racing a copy can do that.
  - It is no weaker against forgery: hops are unsigned, so anyone could already claim fewer, and no one but the destination can make a later emission time.
- **Revisit when:** field data shows paths flapping between routes or links reopening each announce interval, or the interop rig shows the reference refusing what Kouneli rebroadcasts.

### D84. Line budgets for `kouneli-node`, `kouneli-sim` and `kouneli-runner` raised

- **Why:** the three crates reached their spec §3 budgets, which count tests and examples as well as source. Most of each is tests:
  - `kouneli-node`: 3,825 lines of source and 5,175 of tests, at 9,000 of 9,000;
  - `kouneli-sim`: 2,102 and 2,396, at 4,498 of 4,500;
  - `kouneli-runner`: 2,132 and 2,861, at 4,993 of 5,000.

  Work already named needs room: in `kouneli-sim`, nodes on the shared LoRa channel (D82) and Phase 3 item 9's committee tests; in `kouneli-node`, keeping a link that still acknowledges when a path moves (D83's link churn).
- **Choice (the human's, 2026-11-22):** `kouneli-node` 9,000 to 10,000, `kouneli-sim` 4,500 to 6,000, `kouneli-runner` 5,000 to 6,000.
  - **`kouneli-node` is raised, not split.** Its source is modest; a split, like `kouneli-delivery`'s on 2026-11-21 (ADR 0012), would now mostly move tests. The outbound scheduler (`outbound`, `class_shares`, `budget`, about 810 lines of source) stays the seam if it is split later.
  - **`kouneli-sim` gets the most:** it is dev-only and never ships.
- **What it doesn't do:** change how budgets are counted. Counting source and tests separately, or source only, would need spec §3 and `xtask`'s size check to change together.
- **Revisit when:** a crate's source, not its tests, approaches its budget, or budgets are counted apart from tests.

### D85. Simulated nodes on a shared LoRa channel, and what a committee send costs there

- **Why:** Phase 3 item 9's committee tests over LoRa, and the stage-1 cost that ADR 0011's stage 2 is to cut. D82 gave the simulator a shared channel; nodes still talked only over point-to-point links.
- **Choice:**
  - **Nodes join a channel.** `SimNet::add_air` makes one (at most 16), and `join_air` gives a node a radio there and a shared-medium interface at the channel's nominal bit rate. Ranges between nodes can be set before they join, since a node announces the moment it joins.
  - **Packets go out whole, at an RNode's airtime.** A packet of up to the MTU is one transmission whose airtime is that of the parts an RNode sends it in, each at most a LoRa packet with room for the device's header: `kouneli-iface`'s `packet_airtime`, which the RNode driver uses too, so the rule has one implementation. Overlap anywhere loses the whole packet, as losing any part would.
  - **A turnaround per radio.** A frame can't start until a set time after it was queued: `AirRadioConfig::rnode` uses the driver's allowance for the device, 50 ms (*provisional*). Without one, a node answers the instant a frame ends, as its sender's next frame starts, and the two collide every time: the simulator's instant carrier sense can't hear a frame that starts at the same instant.
    - It breaks that tie only when the sender's next frame was queued before the answer was. The engine hands a radio every frame it has room for, so with a queue as long as the backlog, as `rnode(64, 64)` has, it was. With a short queue the sender's next frame is queued as its last one ends, the same instant the answer is, and the two still start together.
    - The driver allows the device's delay before every packet; the simulator lets queued frames go back to back. A seeded jitter on the turnaround would close both gaps, and waits for item 16 to show what the device does.
- **What the committee tests showed** (SF7, 125 kHz, 4/5, listening first with up to 64 slots of 25 ms; *simulated, provisional* until item 16 measures real radios). The figures are from single runs with seeds 42 and 43, not asserted except where said. They vary a little between runs of one seed: the engines draw link IDs from the operating system (D37), which can change the order of link retries.
  - **Links cost the most.** With links on, the default, a group send to 21 members took the sender about 57 transmissions and 10 s of airtime, since each first send also opens a link and link requests go first: nearly three times the transmissions and over twice the airtime. With links off it took 20 transmissions and 4.5 s; to 7 members, 7 transmissions and 1.6 s, all proven, with no collisions. A test asserts one transmission per member with links off, the same as a send to each member in turn.
  - **The 10 s proof wait is too short there.** With links on, 18 or 19 of 20 members got the message but only 1 to 4 receipts were `Delivered`; with a 120 s proof wait, 17 were. The proofs came late, behind the channel's backlog, rather than being lost.
  - **Twenty answers collide.** Members wait out the sender's back-to-back frames, then answer together; a backoff window of 1.6 s is narrow for 20 proofs of about 250 ms each, so many collide. That is what transmit slots (§11) are for.
  - **So one round isn't enough at 21.** The tests require the group send to reach at least three in four members in its first round, then send again to members not yet proven, up to three rounds in all, as an application would.
- **What it doesn't do:** carry the packets as separate parts, model the device's real turnaround or splitting (both *Hardware*, ADR 0005), or change the engine's proof wait or link policy on LoRa. Those are for stage 2's ADR and Ithrane's settings, after item 16's measurements.
- **Revisit when:** item 16 measures an RNode's turnaround, splitting and channel access, or stage 2's ADR is written.

### D86. A link whose path moves is left open, not closed

- **Why:** D83's cost. A destination reached over a long fast route and a short slow one has its path moved to the long route and back within seconds of each announce. A send in that window closed the node's link and started one on the long route, and the next send after the path came back closed that one too: a handshake per announce interval, on LoRa if that is the short route. Before D86 a link whose path moved to another interface or next relay was always closed so a new one could start (D31, D42).
- **Alternatives:** keep the link while it has been heard from lately, and close it otherwise. A destination that really moved would then have its next messages sent on a dead link until they went unacknowledged and the link failed, and its receipts would come back `Unconfirmed` meanwhile.
- **Choice:**
  - **When the path has moved off a link's route, the link is left as it is.** The message goes as a single packet on the path, proven by the recipient as any single packet is, and no new link starts while the old one is open.
  - **A path that moved and came back** finds the link still up, so sends carry on over it with no new handshake.
  - **A destination that really moved** gets its messages along the new path at once, as single packets. The old link carries nothing, so it closes once idle (D43, 6 minutes), and the next send starts a link on the new path.
  - **Held messages** follow the same rule: an attempt whose path moved goes as a single packet.
  - **A message already waiting on the link** keeps its retries there. If the path comes back, or the acknowledgement arrives over the old route anyway, it is proven; before D86 the next send closed the link and gave the message up.
  - **`link_quality`** (§12) reports a link only while it is on its destination's path, so after a move it reports nothing rather than the old route's round trip. A handshake already under way on the old route is left to finish or time out (60 s).
- **What it costs:**
  - **After a real move,** about 6 minutes of single packets instead of a link: the idle wait counts from the last message sent on the link and is paused while one waits for its acknowledgement, so retries of such a message (at most about 5 minutes more, or longer on a link whose window has widened, D148) come first, and its receipt ends `Unconfirmed` if the destination never answers. Each single packet is proven by a signed proof rather than the link's acknowledgement, and the old link's relays keep its slot until it closes. A link carries no more than a single packet does (API-1), so no message waits for the new link. Nothing new is held: the link was already in the table.
  - **A link started in the window.** If the node has no link and its first send falls in the seconds when a longer copy has moved the path, the link starts on the longer route. Sends on the usual route then go as single packets, with a larger header and a signed proof each, until that link has been idle for 6 minutes. Before D86 that cost one handshake.
- **Revisit when:** links carry traffic single packets can't, such as chunked transfers (D32), or field data shows destinations moving often enough that the idle wait matters.

### D87. Group delivery's stage 2: one transmission to the members in range (ADR 0016)

- **Why:** ADR 0011's decision 3. On LoRa, one copy per member costs the sender as much airtime per member as one transmission costs in all: at SF10 with 20 members, 88.6 s against 4.3 s in the simulator (D85, ADR 0016).
- **Choice (the human's, 2026-11-22):** ADR 0016's decisions 1 to 9.
  - **A key per sender,** given over `ami.node` and accepted by each member in a signed message.
  - **Trust anchored in each member's own `define_group`,** so no list leaves the node.
  - **One group packet** carrying a counter, the expected members and the reply slot length inside its token.
  - **Proofs in slots,** whose length the sender sets, with the sender silent until the deadline.
  - **Fallback copies** for members that miss it, and a proof budget of a quarter of a member's airtime.
  - **Duplicates allowed.**
  - It ships Kouneli mode (ADR 0013, D78) as its first capability, `groups`.
- **Takes effect with:**
  - the human's spec patch: §11's group bullet and a §12 rule (the script `apply-group-stage2-spec.py`, drafted with this entry);
  - the invariants GROUP-2 to GROUP-5, and GROUP-1's new wording, with the tests of parts 1 and 2;
  - the wire layouts, with part 1.
- **Built in two parts:**
  1. `ami.node`, the capability field, and key messages with their acceptance;
  2. group packets, proofs in slots and fallback copies, measured over LoRa in the simulator with nodes.
- **Revisit when:** item 16 shows whether members hear a packet end within the slot guard of each other; if not, replies spread at random (ADR 0016's alternative) replace slots.

### D88. How stage 2's keys move (ADR 0016 part 1)

- **Why:** building the key exchange into the engine, and running it in the simulator with a LoRa committee, settled details ADR 0016 left open.
- **Choices:**
  - **A sequence, not a random nonce.** It increases with every key message a sender sends, and the acceptance echoes it.
    - The sender counts only the echo of the last one it sent that member, so a recorded acceptance can't be replayed.
    - A member answers a key it already holds only under a higher sequence (`Refusal::Answered` otherwise), so a recorded key message can't make it transmit again.
  - **Key messages spread out at random:**
    - a group's first key within 10 minutes;
    - a rotated key within 2 hours;
    - a resend between 60 and 70 minutes after the last send.

    In the simulator, eight nodes that defined a group together all transmitted at once, and nearly every key message was lost.
  - **Paths asked for:**
    - a node asks for a path to a member it knows no identity for, and to a member's `ami.node` it has no path to (ADR 0013);
    - an answer with no path is lost, and the sender's resend completes the exchange.

    In the simulator, an eight-node committee had exchanged every key after 70 to 73 minutes, one resend round.
  - **Signature checks on `ami.node` spend the proofs budgets** (the interface's and the node's) rather than budgets of their own.
    - A message spends one only once its fields show it is for this node: the recipient or the key's sender, a group it defined or keys, its length.
    - Junk addressed to `ami.node` still costs a decryption, as any single packet does, but no signature check.
  - **The application's groups reach the engine** through two `Backend` calls, `group_defined` and `group_forgotten`, with defaults that do nothing.
    - The engine keeps the definitions whether Kouneli mode is on or not.
    - Turning Kouneli mode off forgets every key and what peers offer.
  - **The key message is 260 bytes and the acceptance 188,** header included.
  - **Key messages go in `sync` for a group's first key, and in `bulk` for a rotation.** An acceptance goes in `sync` when it takes the first key the member holds from that sender, and in `bulk` otherwise.
- **Left for later, and known:**
  - **Keys go to members over any path,** not only a direct one on LoRa (ADR 0016 decision 1). Which members are expected matters only once group packets go, in part 2, which restricts them.
  - **Every member keys each group it is in,** whether or not it ever sends to it. In Ithrane every member sends.
  - **A member with several destinations in a group** gets a key message for each. It answers each message once per destination, and only one answer counts each time. If the messages cross, a destination can wait an hour for the resend. ADR 0016 expects a node to rank once.
  - **Staleness is judged from the peer table.** That table is emptied when Kouneli mode turns off, and forgets its oldest entries. A key replayed from a sender not in it is judged by counter and sequence alone.
  - **Any announce offering `groups` runs the send check:** at most 1,024 members due, with no signature.
- **Revisit when:**
  - ADR 0013's own budgets and bounded queue for `ami.node` messages are built;
  - an answer held until its path arrives would shorten the first exchange from an hour to minutes;
  - item 16 measures key exchange on real radios.

### D89. Line budgets for `kouneli-node` and `kouneli-mode` raised for group delivery's stage 2

- **Why:** both crates are at their spec §3 budgets, which count tests as well as source, with stage 2 half built (D87, D88).
  - **`kouneli-node`:** 4,313 lines of source and 5,684 of tests, at 9,997 of 10,000.
    - Part 1's engine wiring (`group_keys`) fits, but the tests that would catch its mutants don't. Those tests cover the path requests, admission before signature checks, and the drop while *groups* isn't offered. `cargo mutants` runs `kouneli-node`'s mutants against its own tests only, so the simulator's tests don't count.
  - **`kouneli-mode`:** 1,555 of source and 1,196 of tests, at 2,751 of 3,000.
  - **Part 2 adds to both:**
    - in `kouneli-mode`, the group packet's token contents and the proof tracking, with fuzz targets;
    - in `kouneli-node`, sending the group packet, the sender's silence until the deadline, proofs in slots, fallback copies and the proof budget.
- **Choice (the human's):** `kouneli-node` 10,000 to 12,000, `kouneli-mode` 3,000 to 4,500.
  - **`kouneli-mode` takes stage 2's logic** where it can: state machines with no I/O, as `Exchange` is. So it gets the larger share.
  - **`kouneli-node` keeps only the wiring.**
  - **`kouneli-node` is raised, not split,** as in D84. Its source is still under half its budget, and a split would mostly move tests.
- **What it doesn't do:** change how budgets are counted (D84's note stands).
- **Revisit when:** part 2 lands, if either crate is within 500 lines of its budget again, or a crate's source alone nears it.

### D90. How stage 2's part 2 fits the node (ADR 0016 part 2)

- **Why:** part 2 sends group packets on LoRa, collects proofs in slots and sends fallback copies. Four questions came before its code. The human chose the recommendations below on 2026-11-23, with the part 2 plan.
- **Choices:**
  1. **The engine learns a LoRa interface's timing from its driver,** in `Engine::set_air_timing(interface, AirTiming)`.
     - **What a timing holds:** a group proof's airtime (84 bytes on the wire), the radio's turnaround, its access rule's longest backoff, and the airtime it may spend in an hour.
     - **Why the driver gives it:** `kouneli-node` may not depend on `kouneli-iface` (§3), so the engine can't work it out.
     - **Where it comes from:**
       - `kouneli-runner` works it out from an RNode's settings and region. The turnaround is `start_delay`: the serial write (about 15 ms for a proof) and `DEVICE_DELAY_ALLOWANCE` (50 ms). The backoff is `LISTEN_BACKOFF_MAX` (1.6 s, *provisional* until item 16);
       - the simulator works it out from its channel.
     - **Which interfaces carry group packets:** only those with a timing that also allow encryption, so never UDP broadcast or an amateur band (decision 4). The timing is kept until the interface closes.
     - **What it sets:** a sender's reply slot is the proof's airtime, the turnaround and a 20 ms guard. A member's plausible slots run from its own proof and turnaround to four times that. Group proofs may spend a quarter of the hourly allowance.
     - **What it refuses:**
       - a timing whose quarter allowance can't pay for one proof. At 868.1 MHz the region allows 0.1%, and from SF10 up a proof outweighs 0.9 s, so such an interface carries no group packets and its members get copies;
       - a timing whose own slot it would find implausible.

       A refused timing leaves the interface without one, and nothing reports it yet.
  2. **A group send reaches the engine** through a new `Backend::send_group`, which returns each member's result. It returns nothing where a backend doesn't take group sends, and then `kouneli-core` sends a copy to each member as now. §12 doesn't change.
  3. **Kouneli mode turns on outside tests** through a `NodeOptions` setting, `kounelid --kouneli-mode` and `KouneliOptions.kouneliMode`, off by default.
     - It is offered only by a node that stores its emission times, so key counters increase across restarts.
     - It comes after interop tests show that the reference takes an announce opening with the capability field, and ignores group packets and `ami.node` messages.
     - Ithrane then opts in.
  4. **`kouneli-sim`'s budget is raised** before the committee tests that part 2 needs. The human runs that patch, as with D84 and D89.
- **Built in:** part 2's PRs 1 (this) to 7, in the plan the human approved.
- **Revisit when:** item 16 measures RNode's turnaround and backoff, or shows reply jitter beyond the slot guard (ADR 0016's spread replies).

### D91. What a group packet's replay window can't stop (ADR 0016 decision 3)

- **Why:** reviewing part 2's packets and proofs found two limits that ADR 0016 doesn't state.
- **The limits:**
  - **A member holding a sender's key can poison everyone's window for it.** It forges one packet under that key with a counter far ahead, and every member then refuses the sender's real packets until the sender rotates. ADR 0016 already lets any key holder forge, and no window rule can tell a forged counter from a real one, since both are under the same key. Each of the sender's sends then costs fallback copies to every member.
  - **Windows live in memory.** A restarted member that takes a key again, within the stale bound or with no announce heard from the sender yet, starts that key's window empty. So packets recorded under it open again. ADR 0016's "a recorded packet replayed after the cache has moved on is still refused" holds only while the member runs.
- **What is done:**
  - A member refuses a key it already holds from another sender in the group (`Refusal::Reused`), so one sender's packets can't open under another's window.
  - A packet opens only through the window of the key that opened it.
- **Recommended for part 2's PR 4:** a sender that finds most of its expected members missing a packet's deadline, when they had proven its earlier ones, rotates its key early. That ends a poisoned window within one rotation's spread rather than a day.
- **Revisit when:** keys are kept across restarts, or part 2's PR 4 is built.

### D92. How a member takes a group packet (ADR 0016 part 2, PR 3)

- **Why:** building the member side, and reviewing it, settled details ADR 0016 left open.
- **Choices:**
  - **Only a direct packet is taken:** no hops, no relay, context 0. The context byte is hashed but not sealed, and the slots assume the sender was heard directly.
  - **Each MAC check spends one of the arrival interface's inbound budget,** as decision 3 counts them: up to two for each sender held for the group. A duplicate, caught by §8's cache, spends none.
  - **Proofs are capped where the region sets no airtime limit.** They get `NO_LIMIT_PROOF_BUDGET`, 9 s an hour (*provisional*), so a member holding a sender's key can't make the others prove without end.
  - **A proof is the first frame handed out once its slot starts.** It comes from its own queue of at most 64, ahead of the outbound queues, and is dropped once its slot ends or its interface closes. A proof not yet handed out can't leave late. One the radio holds past its slot can, and nothing recalls it.
  - **The proof budget goes with its interface when it closes.** An RNode that reconnects starts a full bucket, which is a physical event, not one a peer can cause.
- **Not verified:** a slot is timed from when the engine receives the packet. That includes the RNode's serial read, or BLE's, which could move members apart by more than the 20 ms guard (item 16). A driver could pass the time the packet ended on the air instead.
- **Revisit when:** item 16 measures receive-to-engine delay and reply timing on real radios.

### D93. How a sender sends a group packet (ADR 0016 part 2, PR 4)

- **Why:** building the sender side, and reviewing it, settled details ADR 0016 left open.
- **Choices:**
  - **A group send reaches the node through `Backend::send_group`** (D90). It returns each member's result, or `None`, and then `kouneli-core` sends a copy to each member as before. §12 doesn't change.
  - **One interface, one packet.** The LoRa interface with the most expected members gets the group packet, if it has two at least. Every other member gets a copy, queued first so it goes at once rather than after the packet's deadline. If the packet can't be queued, the expected members get copies too.
  - **One wait per interface.** While a packet waits there to leave, or for its proofs, a further group send gets no packet on that interface, so its members get copies.
  - **Expected means "accepted the key packets go under now".** During a rotation that is the previous key. §11's "the sender's current key" should say so in the spec patch.
  - **Silence covers every frame the engine hands out on that interface:** queued frames, the node's own proofs, and relayed announces.
  - **A proof spends one of the arrival interface's inbound budget, then one check from the proofs' signature budgets,** before it is verified (D62).
  - **At the deadline,** each expected member not proven is marked missed and gets a copy. The copy's proof settles the member's original receipt. With no way to send the copy, the receipt is unconfirmed.
  - **A packet still queued after the queue wait** (60 s) ends as one never reported does.
  - **Closing the interface, stopping the node, or turning Kouneli mode off** ends a wait, and its receipts are unconfirmed, with no copies.
  - **A node with several destinations in the group** is expected under its lowest-ranked one, and its others get copies. It delivers the group packet to all of its streams in the group, so they get the message twice, as decision 7 allows.
- **The deadline counts from when the packet ended on the air,** as its driver reports it, not from when the engine handed it over. Members time their slots from when they heard it, so the two agree whatever the driver held ahead of it.
  - **The interface is silent from the handover.**
  - **Reporting:** a driver of an interface with LoRa timing reports each frame as it ends (`Engine::frame_sent`):
    - `kouneli-runner` from the RNode's transmit gate, whose end covers the serial write, the device's delay and the time on air;
    - the simulator from its channel.
  - **Reports reach the runner as events,** like received packets, so a report wakes it and the deadline starts on time.
  - **An RNode reports the later of two ends:** its gate's planned end, and the moment the write finished plus the device's delay and the airtime.
  - **A reported deadline is capped** at the queue wait after the handover.
  - **A packet never reported within the queue wait** didn't go out: the gate refused it, say. Its members get copies, and aren't marked missed. The interface stays silent until then, as nothing reports a refusal.
- **Left for a follow-up:**
  - D91's early rotation, when most expected members suddenly miss;
  - copies to members whose wait ended when an interface closed;
  - a signature budget of group proofs' own, so proofs passed back on another interface can't spend it.
- **Revisit when:** part 2's simulator committees (PR 5) measure the sender's airtime, how long it is silent, and how often the last ranks miss.

### D94. `kouneli-sim`'s line budget raised for group delivery's committees

- **Why:** `kouneli-sim` is at 5,890 of its 6,000 lines (spec §3), 2,516 of source and 3,374 of tests, and part 2's PR 5 is to be built there (D90's fourth choice). That PR runs committees over the shared LoRa channel (D85) with Kouneli mode on. It measures, against stage 1's copy per member:
  - the sender's airtime, and how long its interface is silent;
  - how often the last ranks miss their slots;
  - fallback copies, and receipts settled.

  It needs a node setup with Kouneli mode and group keys, and air reports from the channel (D93), as well as the tests. Item 9's committee tests and item 16's comparison with real radios come after it.
- **Choice (the human's):** `kouneli-sim` 6,000 to 8,000.
  - **Raised, not split,** as in D84. The simulator is dev-only and never ships, and most of what it gains is tests.
- **What it doesn't do:** change how budgets are counted (D84's note stands).
- **Revisit when:** `kouneli-sim` is within 500 lines of its budget again, or its source alone nears half of it.

### D95. What group packets cost on a shared LoRa channel (ADR 0016 part 2, PR 5)

- **Why:** part 2's simulator committees (`kouneli-sim/tests/group_committees.rs`) run real nodes with Kouneli mode on, on one shared channel. Every node is in range of every other, links are off (D85), and radios have no duty-cycle limit, so proofs get `NO_LIMIT_PROOF_BUDGET` (9 s an hour). The proof wait is D85's 120 s. One seed per case.
- **What they show:**
  - **One transmission per send.**
    - Committees of 4, 8 and 21, at SF7 and SF10, each get one group packet: 0.75 s of the sender's airtime at SF7, 4.3 s at SF10.
    - Every member proves it by the deadline, so no copy is sent.
    - Stage 1 sent a copy per member: about 87 s at SF10 for 21 (ADR 0011).
  - **Slots and deadlines:**
    - A slot is 224 ms at SF7 and 974 ms at SF10.
    - With 20 expected members, the deadline is 6.3 s after the packet ends at SF7, and 22 s at SF10.
    - A copy to a member that missed goes out at that deadline, counted from the channel's report of when the packet ended (D93), and the sender transmits nothing before it.
  - **Keys come first, and slowly at SF10.**
    - Checked hourly, every node held every other's key within 2 hours, except a committee of 21 at SF10, which took between 3 and 4 hours.
    - That is 420 key messages of 2.6 s and 420 acceptances of 1.8 s: about half an hour of airtime on one channel.
    - Until then fewer members are expected, and the rest get copies.
  - **A member that misses gets a copy, and the key again.**
    - Out of range of the packet, it gets the copy once.
    - If its proof is lost, it gets the message twice, as decision 7 allows.
    - Either way it is marked missed, so it isn't expected until it takes the key again (D88).
    - The key goes again when the member is next due one: an hour, plus up to 10 minutes, after its last key message (ADR 0016 decision 1). So it goes at once only if that time has passed. In 100 runs straight after the keys were exchanged, it came back within 150 s of the copy 92 times, and within 13 minutes every time. Packets sent before then reach the member as copies.
  - **The proof budget caps honest senders too, across every sender.**
    - A member proves at most 9 s of proofs an hour, whoever sends: about 58 proofs at SF7 (154 ms each) and 10 at SF10 (903 ms each).
    - With two senders taking turns every two and a half minutes at SF10, the members proved 16 packets in 42 minutes. Then both missed the same packet, and each got a copy, so the message twice.
    - So past about 10 group packets an hour at SF10, each further packet costs:
      - the packet itself;
      - a copy per member that missed;
      - the key sent again to each of them, at most once an hour each, and their acceptances.

      That is more than stage 1.
  - **Copies need a proof wait that covers the copies ahead of them.** A single packet's proof wait counts from when the engine hands it to the driver. The copies leave together, and at SF10 each is 4.3 s on the air. With the default 10 s, three copies at SF10 all ended unconfirmed although every member had the message: the third ends about 13 s after it left. This was seen while building the tests, not pinned by one. For 20 copies the last ends about 87 s later.
- **For Ithrane:**
  - set a proof wait on LoRa that covers a copy per member: 120 s at SF10 for 21;
  - keep group sends on a channel within the proof budget's rate (about 10 an hour at SF10);
  - expect a new committee at SF10 to take hours before its sends are single transmissions.
- **Not verified:**
  - **Duty-cycle limits:** keys and copies under the region's limits, which would slow both.
  - **Range:** members out of range of each other.
  - **Contention:** busy channels, where listen-first backoff can push a proof towards the end of its slot.
  - **Real radios** (item 16).
- **Follow-ups:**
  - **Proof waits from the air report:** a single packet's proof wait could count from the driver's report that it ended on the air (D93's `frame_sent`), as a group packet's deadline does, so copies queued together don't time out. *Done in D97.* The advice for Ithrane above changes: at SF10 the default 10 s now covers copies to 7 members, 30 s to 13, and 60 s to 20, where this measured 120 s.
  - **Budget-aware sending:** the sender could leave a member out of the expected map once that member's proof budget would be spent. The sender knows the member's timing and its own packets, but not other senders'.
  - **The budget's size:** whether 9 s an hour where there is no limit is enough for committee traffic. It is *provisional*, D92.
- **Revisit when:** item 16 measures real radios, or Ithrane's committee rate is known.

### D96. Kouneli mode as an option, and what the reference does with it (ADR 0016 part 2, PR 6)

- **Why:** D90's third choice. Kouneli mode turns on outside tests once interop tests show the reference copes, as ADR 0013 and ADR 0016 left unverified.
- **Choices:**
  - **An option, off by default:**
    - `NodeOptions::kouneli_mode` in `kouneli-runner`;
    - `KouneliOptions.kouneliMode` in the bindings, whose status says whether it's on;
    - `kounelid run --kouneli-mode`, whose status shows `kouneli_mode` and `kouneli_node`.

    It offers *groups*, the one capability so far.
  - **Stored emission times are met by construction.** Every node `kouneli-runner` starts keeps an emission-time file, so key counters keep rising across restarts. The engine doesn't check it, so the simulator's and the engine's tests still turn Kouneli mode on without one.
- **What the reference does** (`kounelid/tests/interop_kouneli_mode.rs`, against the pinned reference):
  - **The field:** with stamping on, it takes Kouneli's announce opening with the field, and `ami.node`'s announce, and hands both to its application with the field in their app data.
  - **Through a transport node:** a reference transport node carried `ami.node`'s announce and the key messages and acceptances between two Kouneli nodes. Each ended holding the other's key and expecting it, in about 7 minutes, most of it the random spread before each first key (D88).
  - **Group packets and proofs:** these were sent straight to a reference transport node:
    - a group packet addressed to its own single destination;
    - a group proof.

    Neither reached its application, and it logged no exception. It then answered a path request sent after them on the same connection, which shows it had read them, and it took a single packet from an Kouneli node as usual.
  - **What this doesn't show:** whether a reference node passes a group packet on. It forwards only by header type 2 and by its tables, which these packets don't touch, and Kouneli sends group packets only to members heard directly.
- **Not verified:**
  - **On air:** a reference node on the same LoRa channel as a group packet, since the rig has no radios (item 16).
  - **`ami.node` on several interfaces:** a node announces `ami.node` on the first interface to open, and on all of them only at the next 6-hourly announce. Peers on the others find it by path request until then, as D88's key exchange does.
- **Revisit when:** the reference's release is moved, or Kouneli mode gains a second capability.

### D97. A single packet's proof wait from the air report (D95's follow-up)

- **Why:** D95 found that copies handed to a LoRa radio together time out before their proofs can come back. A single packet's proof wait counted from the handover (D61), so at SF10 three copies all ended `Unconfirmed` with the default 10 s although every member had the message.
- **What the simulator showed first:** counting each copy's wait from its own air report isn't enough.
  - A member can't send its proof while the sender is still transmitting the copies after its own, and the proofs only go once the channel is free.
  - So the first of three copies at SF10 ends about 4.4 s after the handover, and its wait ends at 14.4 s. The channel is busy until 13.3 s, and its proof then takes about a second, plus listen-first backoff.
  - With waits from each copy's own report, none of the three was proven on the seed tried.
- **Choices:**
  - **On an interface with LoRa timing (D90),** whose driver reports each frame as it ends (D93), a single packet's proof wait counts from the latest of:
    - its own report;
    - each later report of this node's frames there that ends while its wait still runs.

    A report doesn't extend a wait that had ended by the time its frame ended. The engine takes no time with a report, so one processed late can still extend a wait that ended in between, if no tick has yet settled it.
  - **Elsewhere** it counts from the handover, as D61 has it. `Receipts` learns which applies from the engine: `left` takes the interface whose driver reports, if it does, and `aired` takes each report.
  - **When the interface closes,** no more reports come. A packet handed there waits from its last report, or else from its handover, as D61 has it, rather than for the whole bound.
  - **The bound:** an awaited packet's last report counts as no later than a queue wait (60 s) after the handover, as a group packet's deadline does (D93). So the node's own continuous sending, a missing report or a clock gone wrong holds a receipt at most a queue wait and a proof wait after the handover: 70 s by default. A report also counts as no earlier than the handover, so a wait never ends sooner than D61's.
  - **An unreported packet waits that whole bound.** It may still have gone with its report lost, so it isn't cut short. One the radio's airtime gate refused stays `Pending` up to 70 s rather than 10 s, and holds one of `RECEIPTS_MAX`'s places meanwhile.
  - **The proof wait in force at the handover** is the one used, as `set_wait` already promised.
  - **Link messages aren't affected:** a link's acknowledgements and retries keep their own timing. **Held messages aren't either:** their proofs count while the hold lasts (ADR 0012).
  - **No spec change:** §12 sets the proof wait's default, not when it starts.
- **What it shows** (`kouneli-sim/tests/copy_proof_waits.rs`): stage-1 copies at SF10, every node in range, links off, with seeds 1 to 5 for each committee:

  | Committee | Copies | Proof wait needed before | Now |
  | --- | --- | --- | --- |
  | 4 | 3 | 30 s | 10 s |
  | 8 | 7 | 60 s | 10 s |
  | 14 | 13 | 120 s | 30 s |
  | 21 | 20 | 120 s | 60 s |

  "Needed" is the shortest of 10, 30, 60 and 120 s past which a longer wait proved no more. For three copies with the default wait, 38 of seeds 1 to 40 proved all three, and none did before.
  - **Past a minute of copies,** about 13 at SF10, the bound starts to bite. Copies to 20 members take about 87 s on the air, so the earliest copies' waits are capped and must cover the rest.
- **Proofs collide, whatever the wait.** Once the copies end, every member's proof contends for the channel at once, and a single packet's proof isn't sent again.
  - At 3 copies, two proofs collided on 2 of 40 seeds.
  - At 7, two were lost on 3 of 5 seeds; at 20, between 4 and 10.

  Those receipts end `Unconfirmed` although the message arrived.
- **For Ithrane:**
  - at SF10 a proof wait of 60 s covers copies to 20 members, where D95 advised 120 s;
  - expect some proofs of copies sent together to be lost, so treat `Unconfirmed` as "not known";
  - for a member that must be confirmed, send again, as D85's committees did.
- **Not verified:**
  - **Real radios** (item 16): the RNode's reports and its listen-first timing on the air.
  - **Duty-cycle limits,** which space a sender's copies and so the proofs between them.
- **Follow-ups:**
  - **Spreading proofs:** members proving copies sent together could spread their proofs, or a sender could space its copies, so their proofs don't collide.
  - **Reporting refusals:** the RNode's airtime gate and the simulator's channel know when they refuse a frame. Reporting that would let its wait fall back to D61's at once, rather than after the bound.
- **Revisit when:** item 16 measures real radios, or Ithrane's committee rate is known.

### D98. Line budgets for `kouneli-node` and `kounelid` raised

- **Why:** both crates are at their spec §3 budgets, which count tests as well as source.
  - **`kouneli-node`:** 12,000 of 12,000, with 5,071 of source and 6,929 of tests. Group delivery's stage 2 (D88 to D97) took the room D89 gave it.
  - **`kounelid`:** 4,998 of 5,000, with 2,372 of source and 2,610 of tests. 1,759 of those tests are the interop suite and its rig, which grows with each thing the reference must be checked against (D96).
- **Choice (the human's):** `kouneli-node` 12,000 to 14,000, `kounelid` 5,000 to 6,000.
  - **Raised, not split,** as D84 and D89 did. `kouneli-node`'s source is still under half its budget, and a split would mostly move tests.
  - **The seam for a later split:** the outbound scheduler (`outbound`, `class_shares` and `budget`) depends on nothing in the engine. It is 428 lines of source and 388 of tests, and D84 named it first. The path machinery (`path_waits`, `path_requests`, `relay_links`) is next, at about 650.
- **What it doesn't do:** change how budgets are counted (D84's note stands).
- **Revisit when:**
  - either crate is within 500 lines of its budget again;
  - `kouneli-node`'s source alone passes half its budget, when the scheduler moves to a crate of its own.

### D99. The radio limits, transmit gate and serial port made radio-neutral (ADR 0015 decision 2)

- **Why:** item 12's first step. The KISS interface shares the RNode's gate, port and channel checks, which were LoRa-shaped.
- **Choice:**
  - **Channels in hertz.** `Region::rules` takes a `ChannelSpan` (centre, and a width in hertz that can't be zero), or a LoRa `Channel`, which converts into one. A 12.5 kHz FM channel can now be stated, and gets the rules of the sub-band it lies in. US 915 still takes 500 kHz only.
  - **Airtime from a bit rate,** beside LoRa's in `kouneli-iface::radio`: `BitRateAirtime` counts the frame's bytes plus a per-frame overhead, a percentage for bit stuffing, and a fixed time for keying up and the tail, which stands for ADR 0015's TX delay and tail. It rounds up and saturates.
  - **The gate moves to `kouneli-iface::radio`.** `TransmitGate::with` takes the region's rules (power already checked), an `AirtimeModel` (LoRa, sent as an RNode sends it, or a bit rate) and a `HostLink` (the link's speed at ten bits a byte, and the device's delay). Nothing else in it changed.
  - **The RNode builds its gate from those parts.** `TransmitGate::new(&RnodeConfig)` stays, with LoRa's airtime and 115,200 baud. `rnode` re-exports everything it did, so no caller and no RNode test changed.
  - **The port moves to `kouneli-iface::serial`.** `open_port_at(path, baud)` takes one of `BAUD_RATES` (1,200 to 115,200) and refuses others before opening. `open_port` is that at 115,200, and the RNode's gate charges its writes at the same constant.
- **What it doesn't do:** add the KISS interface, or any rows to §7. Narrowband ISM channels outside the EU band, and US channels under 500 kHz, are still refused (item 8).
- **Revisit when:** the KISS interface needs more of the gate, such as READY flow control.

### D100. Line budget for `kouneli-iface` raised for the KISS interface

- **Why:** ADR 0015 set `kouneli-iface` at 8,000 lines for the radio-neutral parts, the KISS interface, identification and their tests. Making the parts neutral (D99) took about 550 of them, which leaves 919: 7,081 of 8,000, with 3,648 of source and 3,433 of tests, fuzz targets and examples. The KISS session, its driver over serial or TCP, and identification need about 1,000 to 1,300 more.
- **Choice (the human's):** `kouneli-iface` 8,000 to 9,500.
  - **Raised, not split,** as ADR 0015 decision 5 planned: KISS shares the framing, the serial port and the transmit gate with the RNode.
  - **The seam for a later split:** `radio` (the limits, airtime and the transmit gate) depends on nothing else in the crate, and `serial` only on the RNode's baud rate, so the KISS and RNode drivers could move to a radio crate together.
- **What it doesn't do:** change how budgets are counted (D84's note stands).
- **Revisit when:**
  - `kouneli-iface` is within 500 lines of its budget again;
  - a third radio driver is planned, when the radio parts move to a crate of their own.

### D101. The reference's KISS interface observed (ADR 0015)

- **Why:** ADR 0015 asks for an observation of the reference's KISS interface before Kouneli relies on the format. Its account was read from the reference's source.
- **Choice:**
  - **The capture rig takes `--kiss`.** `rnode_capture.py` plays a KISS TNC on a pseudo-terminal instead of an RNode, with flow control and identification as options, checked before anything is written. Nothing transmits.
  - **What it showed** is in ADR 0015's "Observed" section:
    - at start, TX delay, TX tail, persistence and slot time with the configured values, then the reference's own `0x0F` command, even without flow control;
    - each packet as one data frame on port 0, up to 500 bytes, unsplit;
    - with flow control, one frame until the TNC answers `0x0F`, or 5 s without an answer;
    - identification as a 15-byte zero-padded data frame, never before the first transmission, then on every interval for good with a callsign under 15 bytes.
- **What it doesn't do:** change what ADR 0015 decided Kouneli does. Kouneli's KISS session still sends full duplex off at start, and identifies before its first transmission and at the end (§7). The session settles, against these frames, whether to send `0x0F 01` at start and how long to wait for a READY that never comes.
- **Not observed:** a real TNC, a software TNC such as Direwolf, the AX.25 KISS interface, or what the reference does with frames from the TNC on other ports.
- **Revisit when:** the pin moves, or a real or software TNC is at hand for the KISS interface (item 12).

### D102. The KISS session (ADR 0015 decision 3)

- **Why:** item 12's KISS interface, first its part with no I/O. D101 settles what to do where ADR 0015 left the reference's behaviour to observation.
- **Choice:**
  - **`kouneli-iface::kiss::KissConfig`:**
    - the region and the channel in hertz;
    - the bit rate on air;
    - the transmit power the operator declares, checked against the region, since Kouneli can't set or read a TNC's;
    - the TNC settings: TX delay, persistence, slot time and TX tail;
    - READY flow control, on or off;
    - the TNC's largest frame.
  - **What it refuses:**
    - the amateur region, until a TNC can identify (spec §7);
    - a TNC whose frames can't hold a 500-byte packet;
    - a delay over 2,550 ms, the most its 10 ms units can hold.

    `KissConfig::gate` refuses the same.
  - **Airtime:** the packet plus 4 bytes of HDLC flags and checksum, with 20% more for bit stuffing, at the bit rate. It is keyed for TX delay and tail as the TNC is sent them, rounded up to 10 ms. The gate (D99) charges it against the region's limit (RADIO-1).
  - **`KissSession` at start:**
    - it writes nothing until 2 s after the port opens, as the reference waits (D101);
    - then it writes TX delay, persistence, slot time and TX tail, in ADR 0015's order rather than the reference's (the TNC takes either), and full duplex off;
    - with flow control it adds the reference's `0F 01`, so a TNC that doesn't know `0x0F` never sees it without flow control.
  - **Sending:**
    - `KissSession::frame` makes each packet one data frame on port 0, or names why it never can (empty, or over the MTU);
    - the driver writes it once the gate has admitted it, then calls `sent`;
    - with flow control, nothing more goes until a `0x0F` frame with at least one byte comes back, on any port, as the reference takes it, or until 5 s pass, as the reference waits. A timeout is counted;
    - READY carries no sequence, so a late one releases the next frame early, as with the reference. Flow control protects the TNC's buffer; the gate alone keeps the airtime limit.
  - **Receiving,** from the start, since the TNC is in KISS mode before its settings arrive:
    - data on port 0 at least a packet header long goes up, unchecked;
    - these are dropped and counted:
      - data on other ports;
      - other commands, and READY frames;
      - short data frames of UTF-8 with no control characters, padded with zeros or not: other stations' identification, not malformed;
    - other short frames, and frames the decoder drops, are counted as malformed.

    A callsign of 19 bytes or more would go up as a packet and fail to parse there.
- **A fuzz target** feeds the session reads, sends and time, interleaved.
- **What it doesn't do:**
  - the driver thread, the serial or TCP transport, and `kounelid`'s flags (the next PRs);
  - bound the TNC's own channel access. Its persistence and slot time can hold a frame on a busy channel, and the driver PR chooses the allowance the gate charges for it (`HostLink::device_delay`);
  - identification (ADR 0015's step 4).
- **Revisit when:** a real or software TNC shows a different start-up time or READY behaviour.

### D103. The KISS driver (ADR 0015 decision 3)

- **Why:** item 12's KISS interface, after its session (D102). Something has to run the session on a port, behind the same `Interface` as the other drivers, and choose the allowance D102 left for the TNC's channel access.
- **Choice:**
  - **`kouneli-iface::kiss::Kiss`,** as `Rnode` is (D66, D67): the configuration, the gate and a clock, kept across every time the port is opened. `Kiss::start` runs the session, the gate and a blocking port on a thread of their own.
    - It takes a packet from the queue only once the session may hand one over (READY, D102) and the gate's last frame is over.
    - The gate admits the packet as it is written, so its charge starts then. It's reported sent until the gate's end.
    - A packet that can't be framed is counted as refused before the gate charges anything.
    - Packets go up from the start. Malformed frames lower the interface's score; other stations' identification doesn't.
    - The thread stops when the interface is dropped, the port fails, or the port hangs up.
  - **`InterfaceKind::Kiss`:** a shared medium, with 1,200 bit/s for the announce budget unless configured. The interface takes the configured bit rate. It has no LoRa air timing (D90), so group packets go to its members as stage-1 copies.
  - **The link, `KissLink`:**
    - a serial port, charged at its baud rate;
    - or a TCP connection to a software TNC on this host. `connect_tnc` refuses any address that isn't loopback, gives reads 100 ms and connecting or writing 5 s, and is charged as a 115,200 baud port would be. That over-charges a local connection (*provisional*).
    - Across a network, a frame could reach the TNC any time after its charge, so a remote TNC isn't taken.
  - **Channel access, the allowance D102 left open:** `channel_access`.
    - **What it allows:** 50 ms for the TNC itself, as for the RNode (D64). Then a slot for each wait until the TNC has sent with 99% chance on a clear channel, as KISS's persistence works. Then one slot more, since some TNCs wait a slot before every draw.
    - **Example:** persistence 100 with 40 ms slots gives 450 ms.
    - **A configuration that would need over 10 s is refused** (`KissConfigError::ChannelAccess`), rather than capped below its 99%.
  - **The read loop's hang-up check** (D57) moves to `timed_read`, shared by the RNode and KISS drivers. The RNode's tests are unchanged.
- **What RADIO-1 rests on.** RADIO-1 says no interface exceeds its limit over any window. Kouneli charges each frame from when it is written until the allowance and its airtime have passed. A TNC that sends later breaks that bound, as D64 says of an RNode that waits longer than its 50 ms. That happens:
  - **on a clear channel,** for about 1% of frames by design;
  - **on a busy channel,** for as long as the channel is busy, which nothing bounds.
  - **The excess.** Without flow control, a held frame doesn't hold the next one back: the next is written when the first's charge ends. So the excess can grow to whatever airtime the TNC holds queued.
  - **With flow control,** the next frame waits for the TNC's READY, but only for 5 s. Whether a TNC answers READY once a frame is on air, or once it is buffered, isn't observed (D101). And `0x0F` is the reference's own command, which common TNCs may not know.

  So on KISS, RADIO-1 holds as far as the TNC sends within its allowance. This is the human's to settle against the spec (proposed with this change), as for the RNode's listen-first backoff.
- **What it doesn't do:**
  - open a serial port or connect by itself: the runner and `kounelid` do that (the next PR);
  - measure a real TNC's channel access;
  - rely on a software TNC taking frames that aren't AX.25, which ADR 0015 asks to check before the TCP link is relied on.
- **Revisit when:** a real or software TNC is measured, or the human settles RADIO-1 for radios that do their own channel access.

### D104. Opening a KISS TNC from the runner and `kounelid`, with nothing transmitted yet (ADR 0015)

- **Why:** item 12's KISS interface, its last part for licence-free gear: something has to open the TNC. A TNC sends whatever data frame it is given, while the RNode's radio stays off until hardware confirms it (D69), and item 8 settles the regulations "before anything transmits".
- **Choice (the human's on transmission, 2026-11-25):**
  - **Nothing is transmitted yet, and nothing received is used.** The driver opens the TNC and writes its settings, and holds the interface both ways:
    - every packet to send is refused before the gate charges anything, counted as refused by the radio;
    - every packet received is dropped, counted as dropped. Otherwise the node would learn paths over an interface it can't send on, and with `--transport` relay their announces.
    - Only `kouneli-iface` can turn this off, and only its tests do. So turning it off after item 8 is a change to Kouneli's code, as turning the RNode's radio on is.
    - `kounelid status` doesn't show these counts yet.
  - **`kouneli_runner::KissPort`:** a serial port with its baud rate, or a software TNC's loopback address. `Node::open_kiss(config, port)` builds the `Kiss` from that port, so the gate charges writes at the rate the port opens at. It refuses up front (`KissOpenError`), rather than retrying forever, a port that could never open: a baud rate a serial port can't take, a non-loopback address, or a serial port in a build without serial support. It opens the TNC again whenever it closes, sharing one airtime history, as `open_rnode` does (D67). The reopening loop now takes a start function, shared by both radios.
  - **`kounelid run --kiss PORT --kiss-baud BAUD` or `--kiss-tcp ADDR`:**
    - **Given with either:** region, frequency, channel width, bit rate, declared power and the TNC's largest frame. Each decides what is legal, so none has a default.
    - **Defaults:** the TNC's own settings default to 300 ms TX delay, persistence 63, 100 ms slots and 30 ms tail. `--kiss-flow-control` turns READY on.
    - **Checked twice,** while parsing and at the top of `start`, before the keys file is touched (D68):
      - amateur is refused with the same error as for an RNode;
      - a non-loopback address, a baud rate a port can't take, or a baud rate with TCP is refused while parsing, and the first two again at start;
      - an RNode and a KISS TNC given the same port are refused.
    - **Logging:** as for an RNode, `kounelid` logs the settings, and says once at start if a serial port doesn't exist yet.
  - **`cli.rs` stays under its size:** the flags without a value move to one function, and the usage text to its own file.
- **What it doesn't do:** identification (ADR 0015's step 4), which amateur use waits for; or turn transmission on, which waits for item 8.
- **Revisit when:** item 8 settles the regulations, when transmission is turned on in code.

### D105. Ami is renamed Kouneli, with its wire names kept

- **Why:** the human renamed the project, from Ami (網, "net") to Kouneli (κουνέλι, "rabbit"), before anything is published, the field test runs, or more of Ithrane depends on the old names.
- **Choice (the human's, 2026-11-25):**
  - **Renamed:**
    - every crate, `ami-*` to `kouneli-*`;
    - the daemon, `amid` to `kounelid`;
    - the types and the product name, `Ami…` to `Kouneli…`;
    - "Ami mode" to "Kouneli mode", with `--kouneli-mode` and `NodeOptions::kouneli_mode`;
    - the spec, to `spec/kouneli-spec.md`;
    - the Android library and Kotlin packages, `ami.android` to `kouneli.android`;
    - the interop variables, `AMI_INTEROP_*` to `KOUNELI_INTEROP_*`.
  - **Kept, because they are on the wire:**
    - the `ami.node` destination (§11);
    - the group domains `ami.group`, `ami.group.key` and `ami.group.accepted`.

    Each is hashed or signed into what nodes exchange, so renaming one is a protocol change, for an ADR of its own if ever.
  - **Kept, because they are data:**
    - the known-answer inputs, and the fixtures made from them;
    - the Android library's data directory, `ami`, so a phone keeps its identity.

    A daemon's data directory has no name in it (`keys`, `emission-time`, `control/socket`), so nothing moves there.
  - **One pull request,** made by a script the human ran, since most of what it touches is protected. The size check counts a moved file's every line (`--no-renames`), so this PR is far over its 5,000 lines. The human waived the limit for it alone; the limit stands.
  - **Room made first:** the longer names wrap more lines. So three spots were split beforehand along seams of their own: the FFI tests' helpers, the runner driver's unit tests, and an interop test's setup.
- **What it doesn't do:** rename the GitHub repository or the local folder, which are the human's; or rename Ithrane, which is its own repository's work.
- **Revisit when:** a protocol change is wanted that would also rename the wire names.

### D106. Station identification in the transmit gate (ADR 0015 decision 4, first part)

- **Why:** item 12's step 4. Spec §7 says an amateur interface identifies "before its first transmission, at an interval the operator sets, and when it stops after transmitting", but doesn't say what the interval means for a station that has gone quiet, or how long it may be.
- **Choice (the human's on the three questions, 2026-11-25):**
  - **The interval applies only while the station is active.** It identifies:
    - before a packet, if it hasn't identified within the interval;
    - once the interval has passed since it last identified, if it has sent since, whether or not more is queued;
    - when it stops, if it has sent since it last identified.

    A station that has gone quiet stops identifying. The reference instead identifies on the interval for good once it has transmitted, with a short callsign (ADR 0015, Observed).
  - **The interval is 1 to 10 minutes,** 10 by default: the strict side, as ADR 0015 settles item 8's amateur policy early. The 1-minute floor stops identification crowding the channel.
  - **A callsign is refused outside the amateur region.** That is for the drivers' configurations, the next PRs.
  - **`kouneli-iface::radio::{Callsign, Identification}`:**
    - a callsign is 3 to 15 ASCII letters, digits, slashes or dashes, with at least a letter and a digit, as given;
    - its frame is the reference's, the callsign zero-padded to 15 bytes (`CALLSIGN_FRAME_LEN`), shorter than a packet header, so other stations drop it.
  - **The gate enforces it,** so both radio drivers share one rule:
    - `TransmitGate::identifying` gives a gate a callsign;
    - such a gate refuses a packet with `Refusal::Unidentified` unless the station has identified and the packet's booking ends within the interval of it. So an identification right after the packet still starts within the interval, and frames booked behind others can't stretch the gap;
    - `identify` admits the identification, charged its airtime and booked behind the frames before like a packet, but not parsed as one. It returns the frame to write;
    - `wants_identification`, `next_identification` and `owes_identification` tell a driver when to call it: before a queued packet, on the interval, and at the end. Before a queued packet it assumes the longest one, so it identifies up to one packet's time early rather than have the packet refused;
    - a gate given a callsign after it has sent owes an identification at once.
- **What it doesn't do:**
  - change either driver. The KISS and RNode drivers identify, and refuse amateur use without a callsign, in the next PRs. Until then, `kounelid` still refuses the amateur region;
  - transmit anything: the RNode's radio stays off (D69) and KISS is held (D104);
  - identify when the port fails or hangs up, which nothing can.
- **`kouneli-iface` is at 9,495 of its 9,500 lines.** The drivers' part needs more, so either a raised budget or the radio parts split into a crate of their own, along D100's seam. That is the human's.
- **Revisit when:** item 8 settles the amateur rules, such as a different interval, or identification at the start of every transmission.

### D107. Line budget for `kouneli-iface` raised for identification in the drivers

- **Why:** the gate's identification (D106) left `kouneli-iface` at 9,495 of its 9,500 lines. The KISS and RNode drivers still have to send the identification and refuse a callsign outside the amateur region, about 300 to 400 lines with their tests.
- **Choice (the human's, 2026-11-25):** `kouneli-iface` 9,500 to 10,000.
  - **Raised, not split.** The other way was to move the radio rules (`kouneli-iface::radio`: the limits, airtime, the transmit gate and identification, about 2,450 lines with their tests) to a crate of their own, along D100's seam. They use nothing else in `kouneli-iface`, and `kouneli-sim` uses them more than any other crate does. But that is a larger protected change, whose move would likely need the size check waived, and the crate grows little after the drivers' part: the browser gateway gets a crate of its own (D81).
- **What it doesn't do:** change how budgets are counted, or where any code lives.
- **Revisit when:**
  - a third radio driver is planned, or `kouneli-iface` is within 500 lines of its budget again: split the radio rules out then;
  - the radio rules need a stricter review tier than `kouneli-iface`'s.

### D108. The KISS driver identifies its station (ADR 0015 decision 4, D106)

- **Why:** item 12's step 4, for KISS. The gate decides when a station must identify (D106); the driver has to send it.
- **Choice:**
  - **`KissConfig::identification`:**
    - needed in the amateur region, where `KissConfigError::Amateur` now means no callsign;
    - refused anywhere else, as `CallsignOutsideAmateur`, as D106 decided.
  - **An interval too short to hold an identification, the driver's turn and the longest packet after it is refused** (`IntervalTooShort`, through `TransmitGate::identification_fits`).
    - Otherwise the driver would identify over and over and send nothing else, since each packet would wait for a fresher identification than the last.
    - The driver's turn is one timed read, 100 ms, and with flow control a READY's wait, 5 s, more.
    - At 1 minute this refuses only bit rates below about 90 bit/s, with the default TNC settings.
  - **The driver identifies whenever the gate wants it:**
    - before a queued packet;
    - on the interval while it sends;
    - once more as it stops, if it has sent since.

    Before a packet and on the interval, it does this only once the radio is free and the session may hand a frame over, so READY flow control and the airtime limit apply to it as to a packet. It decides between identifying and the next packet under one lock of the gate, at one time, so a packet it then takes is never refused for want of an identification. The frame is a data frame on port 0, as the reference sends it.
  - **As it stops,** it identifies only if the interface was dropped with the TNC set up, once the last frame is over, without waiting for a READY. After the port failed or hung up nothing can be sent, so it neither waits nor tries, and the interface reads as closed at once.
  - **A write that fails leaves the identification owed** (`TransmitGate::identification_lost`): another start of the same TNC, which shares its gate, identifies before anything else. The airtime stays charged.
  - **A held TNC never identifies** (D104): its packets never reach the gate, so it owes nothing.
  - **Tests alone can shorten the interval below a minute** (`Identification::every`, `cfg(test)`), so the driver's tests don't wait minutes.
  - **`KissSession` takes an amateur configuration with a callsign.** It has no I/O and sends nothing itself; the gate is what holds a packet back until the station has identified.
- **What it doesn't do:**
  - the RNode's identification, the next PR;
  - let `kounelid` take a callsign, or the amateur region: `kounelid` still refuses amateur use, and gives every KISS TNC no callsign;
  - identify after the port fails or hangs up, which nothing can;
  - make sure the identification at the end is written before `kounelid` exits. The driver's thread isn't joined, so a daemon that exits at once may not sign off. The PR that lets `kounelid` take a callsign needs a stop that waits for it;
  - identify early. On the interval it comes up to a turn (100 ms) after it's due, or with flow control up to a READY's wait (5 s);
  - avoid an identification before a queued packet that is then refused, such as an encrypted one: at most one an interval, as nothing was sent.
- **Budget:** `kouneli-iface` was then at 9,904 of its 10,000 lines, within D107's 500, so the radio rules moved out for the RNode's part (D109).
- **Revisit when:** item 8 settles the amateur rules, or a real TNC shows that identification frames need a pause before or after them.

### D109. The radio rules move to `kouneli-radio`

- **Why:** the KISS driver's identification (D108) left `kouneli-iface` at 9,904 of its 10,000 lines. The RNode's needs about 180 more, and D107's trigger for the split, within 500 lines of the budget, was met.
- **Choice (the human's, 2026-11-26):** split, along D100's seam, rather than raise the budget again.
  - **What moves:**
    - `kouneli-iface::radio` becomes the crate `kouneli-radio`, unchanged: the region limits, airtime for LoRa and a bit rate, the duty-cycle limiter, the transmit gate and station identification;
    - its two test files that use nothing else, `radio_limits.rs` and `radio_identify.rs`. The nine RADIO-1 and CRYPTO-1 tests in `radio_limits.rs` are named under the new crate in `spec/invariants.toml`.
  - **What stays:** the drivers, and the tests that use an RNode's configuration (`radio_neutral.rs`, `rnode_transmit.rs`).
  - **`kouneli-iface` re-exports it as `kouneli_iface::radio`,** so no driver, the runner, `kounelid` or `kouneli-sim` changes.
  - **One name changes:** an RNode's gate was built by `TransmitGate::new(&RnodeConfig)`, a method only `TransmitGate`'s own crate may add. It is now `RnodeConfig::gate()`, as a KISS TNC's is `KissConfig::gate(link)`.
  - **It depends on `kouneli-types` and `kouneli-wire` only,** as the module did. `kouneli-iface` may now depend on it too.
  - **It is merged after an adversarial review,** as the other crates whose rules decide what goes on air or on the wire are. In `kouneli-iface` a human merged after an agent's review.
  - **Budgets:** `kouneli-radio` 2,500, holding about 1,900 now. `kouneli-iface` goes from 10,000 to 9,000, holding about 8,000.
  - **The KISS driver's tests no longer set an interval under a minute.** That needed a constructor only this crate's tests could reach, and a crate's `cfg(test)` doesn't cross crates. Instead:
    - the interval test moves the shared gate's clock a minute back;
    - the too-short-interval test uses a slow bit rate at a minute.

    No interval under a minute can be built anywhere.
- **What it doesn't do:** change any rule or behaviour, or have `kouneli-sim` depend on `kouneli-radio` directly. It still reaches it through `kouneli-iface`.
- **Revisit when:** `kouneli-sim` should depend on `kouneli-radio` directly. It can't drop `kouneli-iface` for it alone, as it also uses the RNode's device delay (`kouneli_iface::rnode::DEVICE_DELAY_ALLOWANCE`).

### D110. The RNode driver identifies its station (ADR 0015 decision 4, D106)

- **Why:** item 12's step 4, for the RNode, after the KISS driver's (D108). Until now an RNode took the amateur region with no callsign, and its gate never asked it to identify.
- **Choice:** as D108 for KISS, wherever an RNode doesn't differ.
  - **`RnodeConfig::identification`:**
    - needed in the amateur region (`ConfigError::Amateur`);
    - refused anywhere else (`CallsignOutsideAmateur`).

    `Session::new` refuses both, so an amateur RNode without a callsign, or any other with one, is never configured.
  - **An interval too short to hold an identification, the driver's turn (100 ms) and the longest packet after it is refused** (`IntervalTooShort`). An RNode has no flow control to wait for. At a minute this refuses slow settings, such as SF12 at 7.8 kHz, where a whole packet takes minutes on air; ten minutes holds that one.
  - **The driver identifies whenever the gate wants it:**
    - before a queued packet;
    - on the interval while it sends;
    - once more as it stops, if it has sent since.

    The identification is a packet of the callsign padded to 15 bytes, as the reference's RNode interface sends it.
  - **As it stops,** it identifies only if the interface was dropped with the device set up and the session not failed, once the last frame is over.
    - **It waits out the last frame, however long.** A wait capped at the backlog (30 s), as D108's was, left the identification refused behind a frame with more than a minute still on air, which slow LoRa settings or a slow TNC allow. The gate books nothing to start more than the backlog ahead, and takes no interval shorter than its longest frame, so the wait is at most the backlog and ten minutes. The KISS driver shares this.
    - **A failed port isn't watched for.** After the port fails or hangs up the interface stays open, so nothing is tried; but an interface dropped at that moment tries one write to the failed port, and its error is ignored. KISS does the same.
  - **A write that fails leaves the identification owed,** as with KISS.
  - **The radio stays off (D69).** The driver writes the identification to the device as it writes packets, and the device sends neither.
  - **The two radio drivers share what they decide alike** (`on_air`, crate-private): the next frame under one lock of the gate, the identification as they stop, and when a written frame ends on air. The KISS driver moved to it unchanged in behaviour.
  - **The hardware probe takes `amateur:CALLSIGN`** for its region, since an amateur configuration needs one, though the probe sends nothing to identify.
- **What it doesn't do:**
  - let `kounelid` take a callsign. It still refuses amateur use, and gives every RNode no callsign;
  - make sure the identification at the end is written before `kounelid` exits, as D108 notes for KISS;
  - identify early, or avoid one before a queued packet that is then refused, as D108 notes.
- **Revisit when:** item 8 settles the amateur rules, or a real RNode shows that identification needs a pause before or after it.

### D111. `kounelid` takes amateur radios, and stops cleanly (ADR 0015 decision 4, D106, D110)

- **Why:** item 12's last step. Both radio drivers identify (D108, D110), so `kounelid` can take the amateur region again, as ADR 0015 planned. But spec §7 also wants an identification when the station stops after transmitting, and `kounelid` had no stop of its own: SIGINT or SIGTERM ended the process before any driver could send it.
- **Choice:**
  - **`--callsign` and `--identify-every`:**
    - one callsign for the station, given to every radio in the amateur region, the RNode and the KISS TNC alike, and to no other;
    - the interval is whole minutes, 1 to 10, and 10 unless given (D106);
    - a callsign no radio takes, or an interval without a callsign, is refused, so a mistake shows;
    - an amateur radio without a callsign is refused by its driver's own rules (`ConfigError::Amateur`, `KissConfigError::Amateur`).

    `--region amateur` and `--kiss-region amateur` parse again, and `ArgsError::Amateur` and `RunError::Amateur` are gone.
  - **A clean stop on SIGINT or SIGTERM.** `daemon::run` runs until a future completes, then shuts the node down, waits for its radios to stop, and returns. The first signal completes it. A second ends the process at once, with 128 plus the signal's number, since the wait can be minutes on slow settings.
  - **The signals are taken by nix's `signal` feature, on a thread of their own** (the human's choice). `main` blocks them before the runtime starts any thread, so every thread inherits the block, and one thread waits for them with `sigwait`. No handler runs inside other code, nothing is `unsafe`, and nix is already in the graph for the serial ports and the keys file's lock, so no crate is added. Tokio's `signal` feature would have added `signal-hook-registry`.
  - **`kounelid`'s budget rises to 7,000 lines** (spec §3, the human's choice): the flags, the stop and their tests took it from 5,739 to about 6,200, past 6,000.
  - **The runner waits for the drivers.** Each radio counts its drivers still running, a driver identifying as it stops among them (`kouneli_iface::Drivers`, from `Rnode::drivers` and `Kiss::drivers`). The runner keeps the count of each radio it opens: `Node::radios_running`, and `Node::radios_stopped`, which looks every 50 ms. Waiting on the count, not on the threads, keeps the drivers' threads detached, as they were.
- **What it doesn't do:**
  - transmit: the RNode's radio stays off (D69) and the KISS TNC is held both ways (D104), so the identifications reach the device and go no further;
  - bound the wait at the end: a driver blocked writing to a port that has stopped taking bytes keeps `kounelid` waiting until a second signal;
  - wait for a driver started after the wait began. On `kounelid`'s single-threaded runtime none can be, as opening and stopping take turns; an application running the node on several threads could start one as the node stops, and it still identifies if it owes it;
  - wait for the device to send the identification: a driver is done once it has written it to the port. Closing a serial port can reset some RNodes, which might lose a frame still on the device. While the radio is off (D69) nothing is sent anyway; hardware testing should check it;
  - identify on SIGKILL, or on a signal other than SIGINT and SIGTERM.
- **Revisit when:** item 8 settles the amateur rules, or `kounelid` runs somewhere signals don't reach it, such as a service manager that stops it another way.

### D112. When a driver looks again moves into `kouneli-node` (ADR 0014 decision 2)

- **Why:** the browser gateway's first step. ADR 0014 has the browser node's driver share the rules `kouneli-runner`'s applies, in `kouneli-node`, before `kouneli-wasm` exists (§2 principle 5). The emission-time arithmetic was there already (D58). How soon to look again while frames wait was in the runner's driver: a second after a failed emission-time write, and 5 ms while frames or a relay wait for a full interface.
- **Choice:**
  - `Engine::look_again_within`, with `EMISSION_RETRY` (1 s) and `ROOM_RETRY` (5 ms). It is a delay, not a time: a driver takes the earlier of it and `next_wake`, and counts the delay from its own clock, as the runner did.
  - The runner's driver calls it, and its emission-time store waits `EMISSION_RETRY` between failed writes. Its behaviour is unchanged.
- **What was there already:** the ADR's "choice of what to send next" is `Engine::next_frame_where`, which the runner and the simulator both call, so with this the step is done.
- **What it doesn't do:** move the rest of the driver's loop. Ticking when `next_wake` passes, storing the emission time before taking frames, and taking frames only for interfaces with room are each one engine call, which the simulator's loop makes too. Opening an interface that doesn't allow encryption, and reporting frames that ended on air, stay with the runner, as the browser's one WebSocket allows encryption and has no air.
- **Revisit when:** `kouneli-wasm`'s driver needs more of the loop than this.

### D113. `kouneli-ws` and its handshake (ADR 0014, D81)

- **Why:** item 13's second step starts. The gateway's WebSocket server is written here, since no WebSocket library fits the deny policy (D81), and its first part is the upgrade handshake: the bytes a browser sends before it can send packets.
- **Choice:**
  - **The crate** (the human's protected edits):
    - its §3 row: types, crypto, wire and iface, 1,500 lines. ADR 0014's row left out crypto, which the handshake's SHA-1 goes through;
    - placed above `kounelid`, which may now depend on it for the gateway, and below `kouneli-core`, whose "all of the above" would otherwise take it in;
    - merged after an adversarial review (the human's choice), since it parses bytes from the internet.
  - **SHA-1 is only `kouneli_crypto::websocket_accept`:** the key and RFC 6455's GUID, hashed for the accept value. SHA-1 isn't exported on its own, so nothing else can use it.
  - **`read_upgrade` reads a request as it arrives,** waiting while it hasn't ended, and refuses one that doesn't end within 4,096 bytes or has more than 32 headers. It takes only what a browser sends:
    - `GET`, a path and `HTTP/1.1`, one space apart. An absolute-form target, which RFC 9112 has servers take, is refused: browsers and proxies don't send one;
    - no body: a `Transfer-Encoding`, or a `Content-Length` other than 0, is refused, so what follows the request can only be read as frames;
    - lines of printable ASCII, tabs only in values, no bare CR or LF, and no folded lines;
    - `Host`, `Upgrade: websocket`, `Connection` with `upgrade`, version 13, a key of 16 bytes in base64, and an `Origin`, each given once.

    Names and tokens are read regardless of case. Other headers are skipped. A subprotocol or extension a browser offers is ignored, so none is agreed. A browser fails a connection whose page offered subprotocols and got none, so `kouneli-wasm` offers none.
  - **Each refusal has its status,** sent before closing:
    - 431 for too large;
    - 405 for another method;
    - 426 with `Upgrade: websocket` and `Sec-WebSocket-Version: 13` for another version;
    - 403 for no origin, or one not allowed;
    - 400 for the rest.
  - **`Origins`:**
    - the operator's list, at most 16, each checked to be `http` or `https`, a host, and an optional port;
    - compared whole, regardless of case. A listed origin's default port, 80 for `http` or 443 for `https`, is dropped, as browsers leave it out of theirs;
    - with none listed, only pages on localhost, 127.0.0.1 or [::1].

    A request with no `Origin` is refused, so a program that isn't a browser has to send one.
  - **A fuzz target** (`handshake`) checks that it waits only while no request has ended and one still can, and refuses only once one has or none can. A request taken ended within the limit, was waited for until then, and reads the same from just its own bytes.
- **What it doesn't do:**
  - frames, the listener, connections, pings or limits, which come next;
  - check the path or `Host`. A gateway has one listener, and the proxy in front routes by them;
  - HTTP/2 or RFC 8441's extended `CONNECT`. A proxy in front speaks HTTP/1.1 to the gateway.
- **Revisit when:** a proxy that zone boxes use sends a request this refuses, such as a header split over two `Connection` lines, or one longer than the limit.

### D114. `kouneli-ws`'s frames (ADR 0014, D81)

- **Why:** after the handshake, a browser and the gateway exchange frames (RFC 6455 §5). D81 has `kouneli-ws` write them itself, so their limits are its own rather than a library's settings.
- **Choice:**
  - **`read_frame` reads a frame as it arrives,** waiting while it hasn't all come, and takes only:
    - a binary message in one frame, at most the MTU: one packet (spec §7);
    - a ping, pong or close, whole and at most 125 bytes;
    - each masked, with no extension bits, its length in its shortest form.
  - **Text, fragments and size are refused from the header,** before the data is waited for, so a connection holds at most `FRAME_MAX` (508) bytes. A close's code and reason are checked once its data, at most 125 bytes, has come. Each refusal is a `Fault` whose code the gateway closes with:
    - 1002 for what RFC 6455 forbids: no mask, extension bits, a reserved opcode, a long or fragmented control frame, a continuation (its message's first frame was already refused), a length not in its shortest form, or a close with a code it may not carry: one never sent (1004 to 1006, 1015) or unassigned below 3000 or over 4999;
    - 1003 for text, or the first frame of a fragmented message, which spec §7 refuses;
    - 1007 for a close whose reason isn't UTF-8;
    - 1009 for a message over the MTU.
  - **A close's code is kept,** so the gateway can echo it; its reason is checked, then dropped.
  - **`Frame::encode`** writes the gateway's frames: whole, unmasked, within the same limits. A close code it may not carry gives nothing.
  - **A fuzz target** (`frame`) checks that it waits only while fewer than `FRAME_MAX` bytes have arrived, and bytes past them change nothing. A frame taken ended within them, was waited for until then, and reads the same from just its own bytes, and a browser reads back what the gateway sends for it. A refusal holds as bytes arrive, and text, fragments and size are refused from the header alone.
  - **The budget.** Frames take `kouneli-ws` past ADR 0014's 1,500 lines, which assumed a library would frame. The human's §3 patch raises it to 3,000, for the listener and connections still to come.
- **What it doesn't do:** the connection that uses it: answering pings, echoing a close, the gateway's own pings every 30 s, and closing after 600 s of silence. Those come with the listener.
- **Revisit when:** a browser or proxy sends something this refuses that RFC 6455 allows, such as a message split into frames.

### D115. `kouneli-ws`'s listener and connections (ADR 0014)

- **Why:** with the handshake (D113) and frames (D114), the gateway can take browsers' connections. Each becomes an interface, as an accepted TCP connection does.
- **Choice:**
  - **`kouneli-iface` lets a driver outside it build an interface:**
    - `Interface::driven(id, kind)` gives the interface, the driver's `Uplink`, and the queue of packets to send;
    - `Uplink::deliver` and `Uplink::bad_frames`, and `Interface::hold` for the driver's tasks, are now public;
    - `InterfaceKind::WebSocket`: point to point, at IP speeds.
  - **`listen_ws(addr, origins, config)`** binds only the address given (D12). `WsAcceptor::accept` hands each connection over as an interface as soon as it's accepted, so a slow handshake can't hold up the next accept.
  - **The cap.** 16 connections by default, at most 32 (`CONNECTIONS_MAX`); a larger setting is held to 32. A connection past the cap is closed at once. There's no per-address limit, since behind the proxy every connection comes from it.
  - **Each connection:**
    - **the handshake** within 10 s from the accept, however the bytes trickle in, or it closes. A refused request gets its status, then the close, and counts as a bad frame; nothing queued is sent. Frames sent along with the request are kept, and packets queued before it follow the 101;
    - **packets** both ways, one a binary message. A packet shorter than a header counts as a bad frame and isn't handed up;
    - **faults** close with their code (D114) and count as bad frames;
    - **pings** answered with the same data, and a close echoed with its code. Nothing follows a close: the reader stops the writer, under the write lock, before sending it (RFC 6455 §5.5.1);
    - **the gateway pings every 30 s** on a fixed schedule. A ping that's due goes before queued packets, so a backlog can't put it off and a browser that only receives still answers;
    - **closed when no valid packet and no pong comes for 600 s** (ADR 0014). A browser's own pings, and packets shorter than a header, don't count;
    - **closed when one write waits 30 s** for the browser to read, which takes enough traffic to fill the socket's buffers. A browser that doesn't read on a quiet link is closed by the idle rule instead, since it can't answer pings.
  - **Two tasks,** a reader and a writer, as the TCP driver has; either ending stops the other. The reader answers pings and closes through the writer's half, behind a lock, so frames never interleave. Tokio's `select!` isn't used, since its macros would add a dependency.
  - **Settings** are `WsConfig`, all *provisional*: the cap, the 30 s ping and the 600 s idle are ADR 0014's; the 10 s handshake and 30 s write timeout are the TCP driver's. Nothing here checks their lower bounds (a zero ping interval pings without pause); `kounelid`'s flags will.
- **What it doesn't do yet:**
  - the gateway in `kounelid`: its flags, binding, origins, and closing the listener when transport goes off;
  - the shared budget for signature checks and new paths across all gateway connections;
  - relaying browsers' announces onto IP interfaces but not radio ones (`kouneli-route`);
  - a close frame when the node drops the interface. The connection is just closed, which a browser sees as 1006;
  - reading out what a browser sent before dropping a closed connection. With unread bytes, the operating system may answer with a reset, losing the close or refusal before the browser reads it. The browser then sees 1006, which closes it all the same.
- **Revisit when:** a proxy in front closes connections that 30 s pings should keep open, or the gateway's connections need limits per browser.

### D116. The gateway in `kounelid` (ADR 0014)

- **Why:** item 13's third step. `kouneli-ws` can listen for browsers (D115); a node must run it.
- **Choice:**
  - **Flags:**
    - `--gateway ADDR`, once: one gateway a node, off unless given, bound only there (D12);
    - `--gateway-origin ORIGIN`, at most 16, each checked as it's read. With none, only pages on this machine;
    - `--gateway-connections N`, 1 to 32, 16 unless given.

    A gateway setting without `--gateway` is refused, as is a gateway without `--transport`: a node with a gateway relays (ADR 0014), and saying so beats switching relaying on behind the operator's back.
  - **The accept loop is the runner's.** `kouneli-runner` may not depend on `kouneli-ws` (§3), so `Node::accept_from(accept)` takes any acceptor as a closure and runs the loop `Node::listen` runs: a fresh interface ID each time, the same wait after an accept error, interfaces the node can't take yet closed and counted, and an end when the node stops. `Node::listen` now runs on it too, so there is one loop.
  - **An address in use stops `kounelid`** before it runs, as `--listen`'s does.
  - **The log** says where the gateway listens, its cap, and that TLS is the web server's in front of it.
- **What it doesn't do:**
  - **close the gateway when transport goes off.** ADR 0014 asks for it, but `kounelid` can't switch relaying off while it runs: `--transport` holds for the daemon's life. It comes with whatever switches it, such as a control command;
  - **show the gateway in `status`,** which lists TCP listeners only;
  - **the shared budget** for signature checks and new paths, and **the announce rule** for radio interfaces, which come next, both before a gateway faces the internet.
- **Revisit when:** something switches a running `kounelid`'s relaying, or an operator needs more than one gateway on a node.

### D117. The gateway's shared budgets (ADR 0014)

- **Why:** each browser's connection is an interface with its own budgets (§8, §13), and the node's budgets cap them all. At 20 announce checks a second each, five browsers could take the node's 100 between them, leaving its peers and radios nothing. ADR 0014 gives all gateway connections one shared budget for signature checks and new paths, besides each one's own.
- **Choice:**
  - **Four shared budgets in `AdmissionConfig`, two peers' worth each.** Spec §7's "one shared budget for signature checks" is one of each kind the node already keeps apart (D62, D63):
    - `verify_gateway`: 40 announce signature checks a second, bursts of 80;
    - `verify_proofs_gateway`: 200 checks a second of link and delivery proofs passed back, bursts of 200;
    - `verify_own_links_gateway`: 200 checks a second of proofs and acknowledgements on the node's own links, bursts of 200. Apart from the proofs', so hostile browsers flooding proofs can't stall other browsers' links with the node, as D63 keeps them apart for the node;
    - `new_paths_gateway`: 60 new destinations a minute, bursts of 120.

    All are *provisional*, and a zero refuses the configuration.
  - **Taken with the others or not at all.** A gateway interface's check needs its own budget, the node's and the shared one; a new destination needs its own, the shared one and its identity's. A refusal by any of them spends none of the others, and tests check each order.
  - **Which interfaces are the gateway's:**
    - `Router::mark_gateway` marks one, within the interface limit, and `remove_interface` forgets it;
    - `Engine::mark_gateway` marks an open interface;
    - the runner marks every `InterfaceKind::WebSocket` interface as it opens, before the interface takes any frame, and closes one it can't mark.
  - **`router/mod.rs` was at its 400 lines,** so the router's budget methods moved to `router/budgets.rs`.
  - **`kouneli-route`'s §3 budget** rises from 4,500 to 5,500 lines (the human's patch), for these and the announce rule that comes next.
- **What it doesn't do:** keep browsers' announces off radio interfaces. That is a relaying rule rather than a budget, and comes next.
- **Revisit when:** a field test shows two peers' worth is too much for a radio node, or too little for a zone box serving many pages.

### D118. Listeners open to the internet (ADR 0017)

- **Why:** Ithrane is a public ledger whose validators reach each other over Kouneli, so its listeners face strangers. Today one host with an IPv6 block can fill a listener, junk holds a slot for 10 minutes, and accepted connections can take the interface table a validator's redial needs (ADR 0017's context).
- **Choice (the human's, 2026-11-29):** ADR 0017's decisions 1 to 6, built in the order it gives, each in its own change:
  1. connections counted per IPv4 address or IPv6 /64, and per IPv6 /48;
  2. a full listener evicting from its most crowded network group;
  3. room kept for listed peers;
  4. room in the interface table for the node's own interfaces;
  5. interface access codes compatible with the reference's, after observing them, with the human's spec patch;
  6. `kounelid` flags for the limits.

  No cooldown after a close. It revisits D28's "no eviction of a poor peer", and supersedes D12's "not in the MVP" for access codes.
- **Revisit when:** a field test or a deployment shows an attack these don't bound, or limits that shut out honest peers.

### D119. Listeners count IPv6 peers by block (ADR 0017 decision 1)

- **Why:** an acceptor counted each address apart, so one host with an IPv6 /64, which it usually holds whole, could take all 16 of a listener's connections, and a home /56 holds 256 /64s.
- **Choice:**
  - **`max_per_address` counts an IPv6 address by its /64 block,** and an IPv4 address by itself, as before. Each block holds at most 4 connections by default.
  - **`TcpConfig::max_per_site`:** at most 8 connections from one IPv6 /48 by default. IPv4 addresses have no site, since a /24 would lump strangers together and one address is already a NAT's worth.
  - **An IPv4-mapped address** (`::ffff:a.b.c.d`), as a dual-stack listener reports an IPv4 peer, counts as its IPv4 address. Counted as IPv6, every IPv4 peer would share one /64.
  - **Bounded:** each count's map holds at most one entry per connection held, within the total, and a count is forgotten at zero.
  - All values *provisional*. `kounelid` takes the defaults until decision 6's flags.
- **What it doesn't do:** stop an attacker with addresses in four /48s, or four IPv4 addresses, from filling a 16-slot listener. ADR 0017's decision 2, evicting from the most crowded network group, comes for that.
- **Shared blocks:** peers reaching a listener over link-local addresses (`fe80::/64`) share one block, and IPv4 clients behind NAT64 (`64:ff9b::/96`) share one too. Neither is a setup Kouneli's TCP targets; if one appears, it gets its own rule.
- **Revisit when:** honest peers share a /64 or /48 often enough to be refused, or decision 2 lands.

### D120. Room in the interface table for the node's own interfaces (ADR 0017 decision 4)

- **Why:** every connection a listener or the gateway accepts takes one of the interfaces routing tracks, 64 by default (D8), and one past the table is closed. `kounelid` took up to 64 `--listen` flags of 16 connections each, so two listeners and a full gateway already reached 64. An attacker filling them would also have shut out a redial to a validator.
- **Choice:**
  - **`kounelid run` refuses a configuration that could need more interfaces than the node tracks:** every listener full at 16, the gateway full at `--gateway-connections`, and one for each `--connect`, `--udp`, RNode and KISS TNC. A dialled connection is dialled again only after it closes, so it takes one. `ArgsError::Interfaces` names both counts.
  - **`--interfaces N`,** 1 to 256, given once, sets the table's size; out of range is refused, not lowered. A size below 64 is checked the same way. It sets `NodeOptions::max_interfaces`, which the runner passes to routing. `kouneli-node` re-exports `INTERFACES_MAX` so the flag's limit is routing's own.
  - **The check runs while parsing,** so a refused configuration starts nothing.
  - **Not in routing:** keeping room there for dialled interfaces would need routing to know which were dialled; `kounelid` knows its whole configuration.
- **What it doesn't do:**
  - count interfaces an application adds to the runner itself; only `kounelid`'s configuration is checked;
  - close a brief window: an accepted connection gives its slot back as its reader ends, but routing forgets it only once the driver reads the close, after any packets still waiting. A new accept in between puts routing one past the count, so a table filled exactly by plan can refuse a redial then, which backs off and tries again;
  - set the per-listener limit, which is `TcpConfig`'s default until decision 6's flags.
- **Revisit when:** decision 6 makes listener limits flags, so the count follows them, or a configuration needs more than 256.

### D121. Flags for the listeners' limits (ADR 0017 decision 6)

- **Why:** every `--listen` took `TcpConfig`'s defaults, so an operator couldn't tighten a public listener or loosen one for known peers, and four listeners filled the interface table with no way to fit a fifth but `--interfaces` (D120).
- **Choice:**
  - **`--listen-connections N`, `--listen-per-address N` and `--listen-per-site N`:** connections in all, from one IPv4 address or IPv6 /64, and from one IPv6 /48 (D119), each 1 to 256 and given once. Out of range is refused, not lowered. Each applies to every `--listen`; per-listener flags wait until someone needs two listeners with different limits.
  - **`--listen-per-site`** goes beyond ADR 0017's list, which predates D119's site limit.
  - **They need a `--listen`,** as the gateway's settings need `--gateway`.
  - **The interface table's check (D120)** counts each listener at `--listen-connections`, so a smaller limit makes room for more listeners or interfaces.
  - **`RunConfig::rnode` is boxed,** as `kiss` and `gateway` are: the new `listen_config` would otherwise make `Command::Run` too large beside its other variants (Clippy's `large_enum_variant`).
- **What it doesn't do:** the kept slots and peer list (`--listen-peers`, `--listen-kept`), which come with decision 3; a per-address limit above the total is taken, and the total binds.
- **Revisit when:** two listeners need different limits, or decision 3 lands.

### D122. A full listener evicts from its most crowded network group (ADR 0017 decision 2)

- **Why:** a full listener refused every newcomer, and 19 bytes of junk every 10 minutes kept each slot. An attacker with a few addresses held a public listener shut.
- **Choice:**
  - **Groups:** an IPv4 /16, or an IPv6 /32. A mapped IPv4 address is in its IPv4 group, as for the blocks (D119).
  - **When only the total is reached,** the listener counts its connections by group. If the newcomer's group, with it, would hold fewer than the most crowded group holds now, the newest connection of the most crowded group is closed and the newcomer takes its slot; on a tie, the newest among the tied groups. Otherwise the newcomer is closed, as before.
  - **The address and site limits refuse first.** A group holds its own blocks and sites, so evicting from another group never makes room under them.
  - **The evicted slot is given back at once,** under the same lock that reserves the newcomer's, so concurrent accepts can't pass the total. Its reader and writer are then stopped, even if the connection's tasks are handed over only after.
  - **The cost:** counting groups walks the connections held, at most the total, on each accept made when full.
- **What it doesn't do:**
  - **Look at what a connection sends:** junk passes framing, so ADR 0017 chose not to.
  - **Protect honest peers in a crowded group:** many peers in one cloud provider's /16 or /32 are evicted first. Kept slots for listed peers (decision 3) cover validators.
  - **Close the interface-table gap (D120):** each eviction frees a slot before routing forgets the evicted interface, so routing may briefly hold one more for each eviction under way.
- **Revisit when:** decision 3 lands, or field data shows honest peers evicted.

### D123. Application data in announces (ADR 0018)

- **Why:** Ithrane's peer discovery (its PR 132) carries a validator's 121-byte signed binding in its destination's announce, so nodes that have never linked to a validator still learn where it is. The §12 API let an application neither set its announce data nor hear others' announces.
- **Choice (the human's, 2026-11-29):** ADR 0018's decisions 1 to 4, built in the order it gives, each in its own change, after the human's spec §11 and §12 patch and shared vectors:
  1. `set_announce_data` for an aspect, before or after subscribing, up to 256 bytes, refused rather than cut short;
  2. the layout: Kouneli mode's field, fixed at 7 bytes in every version, then the application's bytes, with the field stripped for readers;
  3. `announces`, a bounded stream of the announces heard for an aspect, each later one once per destination, past routing's rate limit;
  4. a change announced at once within the identity's pace, a burst of 5 then one a minute.
- **Revisit when:** Kouneli stamps or uses ratchets, another application needs more than 256 bytes, or radio measurements (item 16) show the larger announces cost too much.

### D124. Setting announce data, and where it goes (ADR 0018 decisions 1 and 2)

- **Why:** D123; Ithrane's 121-byte binding rides its destination's announce.
- **Choice:**
  - **`Network::set_announce_data(aspect, data)`**, passed by `kouneli-core` to the backend unless the node has closed. The engine holds the data by the aspect's name hash, so it may be set before `subscribe` registers the destination and goes in its first announce.
  - **The engine refuses,** in this order: `ami.node` (`ReservedAspect`), more than 256 bytes (`TooLarge`), data whose first 4 bytes are `0x00 a m i` (`Reserved`), and a new aspect when data is held for 16 (`TooManyAspects`). Replacing or clearing one held needs no room. A backend without it says `Unsupported`.
  - **Every announce the node signs for the name** carries Kouneli mode's field while the node offers it, then the data, a copy the engine keeps. `ami.node`'s carries the field alone. A build-time check keeps the fixed part, the field, 256 bytes, an 18-byte stamp and a 32-byte ratchet within an announce's payload.
  - **Peers read the field from the ratchet and app data together.** With 32 bytes or more of app data, a relay could move the field into a ratchet (D19) and peers would read no capabilities. The signed bytes after the random hash are the same under both readings, so the field is read from them.
  - **The field stays 7 bytes in every version** (`FIELD_LEN`). `kouneli_mode::after_field` strips a field of any version for readers, and an app data opening with only part of the magic is all the application's. Data cut short after the magic leaves nothing.
- **What it doesn't do yet:**
  - **announce a change at once:** a change goes out with the destination's next announce (the 10-minute timer, an interface opening, or a fresh answer), until decision 4 adds the per-identity pace;
  - **deliver others' data:** `announces` and the shared vectors for the layout and the stripping come with decision 3, the first point where the layout can be observed through the API, where ADR 0018's order put them with this change.
- **Revisit when:** decision 3 or 4 lands.

### D125. Hearing announces for an aspect (ADR 0018 decision 3)

- **Why:** D123; an application learns which destinations announce its aspect, and what data they carry, past routing's per-identity rate limit, so replays of older announces can't hide a newer one.
- **Choice:**
  - **The streams live in `kouneli-core`,** beside the message streams, behind `Inboxes` but under a lock and bounds of their own: `Inboxes::announces(aspect)` opens or shares one, and a backend hands verified announces to `Inboxes::hear_announce`. The simulator, which runs the same engine, gets them unchanged. `HeardAnnounce` is in `kouneli-core` too, as `InboundMessage` is, where ADR 0018 placed it in `kouneli-types`; it has no public constructor, since §12 gives none.
  - **The last delivered per destination is kept with the streams,** in `kouneli-core`, where ADR 0018 placed it in `kouneli-node`, so every backend keeps it the same way. **Delivered means taken by the application** (`try_recv` or `recv`), not queued. An announce dropped from a full stream, or left when the last handle goes, was never delivered, so a copy of it heard again may come: a flood that pushes a genuine announce out doesn't also bar its next copy. While one waits, a copy or an older announce for its destination is refused, and only a newer one replaces it. Marks outlive the stream that set them: a stream reopened for the aspect gets only announces later than those already delivered.
  - **`Network::announces`** refuses a closed node (`Closed`), then asks the backend (`Backend::hears_announces`, `Unsupported` by default; the engine refuses `ami.node` as `ReservedAspect`), then opens the stream (`TooManyStreams` past 16). Refusing `ami.node` is the backend's, since `kouneli-core` doesn't depend on `kouneli-mode`; `Inboxes::announces` itself opens any aspect.
  - **The engine hands over every verified announce from another identity,** before routing decides what to do with it. The data is the signed bytes after the random hash, a ratchet included, with a leading field of any version stripped (`kouneli_mode::after_field`), and is copied only when a stream queues it.
  - **Limits** in `kouneli_types::limits`: `ANNOUNCE_STREAM_CAPACITY` (256), `ANNOUNCE_STREAMS_MAX` (16) and `ANNOUNCE_DESTINATIONS_REMEMBERED` (4,096).
  - **The shared vectors** (`spec/vectors/api/announce-data.toml`, with D124's) add three steps: `set_announce_data`, `announces` and `expect_announces`, whose `data` is a length and byte or hex. They run with Kouneli mode off on every node, as the other vectors do, so they show the data coming back as set; the node's tests cover stripping the field. They set data before a destination is first announced, since a later change waits for decision 4.
  - **The budgets:** the human raised `kouneli-core`'s §3 budget to 3,000 and `kouneli-runner`'s for the vector steps.
- **What it doesn't do yet:**
  - **the FFI:** `kouneli-ffi` offers neither method yet.
  - **announce a change at once:** decision 4.
- **Revisit when:** decision 4 lands.

### D126. Announcing a change at once, within the node's pace (ADR 0018 decision 4)

- **Why:** D123; a validator's new binding should reach peers without waiting up to 10 minutes, but receivers charge one routing change a minute per identity, with a burst of 5, so changes paced only per destination would be refused far away.
- **Choice:**
  - **A change to a registered destination's data signs a fresh announce of it on every open interface,** at once if the pace allows, otherwise once it does. Setting the data it already has, clearing data it doesn't have, or setting data before the destination is registered signs nothing; the destination's first announce carries the data.
  - **The pace is per identity:** a burst of 5 signatures, then one a minute, kept as the time its bucket is next full. Every announce the node signs takes from it, when it is signed: registering, the 10-minute timer, an interface opening, a fresh path-request answer and `ami.node`'s. Only a change waits for it, and signatures made while it is empty run up no debt.
  - **A destination's changes while it waits go out as one announce,** with whatever data is held when it goes. Destinations go in the order they first changed, so one changed often can't starve another. Any announce of the destination signed for every open interface, such as the periodic one, ends its wait; one for a single new interface doesn't.
  - **With no interface open, a change waits for one,** since opening an interface announces every destination anyway. The node's other announces still sign with none open, as before, and spend the pace.
  - **`Engine::set_announce_data` takes the time,** as `register` does, and the backend tells its driver frames are queued. `Engine::next_wake` includes when a waiting change can go.
- **What it doesn't cover,** as ADR 0018 says: a node with more than 5 destinations already exceeds receivers' burst on each 10-minute round, and a peer that reconnects makes the node sign again (D33), which spends the pace. So anyone who can reconnect to one of the node's listeners about once a minute can hold a change back until the next periodic announce, at most 10 minutes. Until a waiting change goes out, a path request is answered with the announce last sent on its interface, with the old data.
- **Revisit when:** item 16's radio measurements show the pace or the airtime of announces with data needs changing.

### D127. Announce data in the bindings (ADR 0018)

- **Why:** D125 left `kouneli-ffi` without either method, and `android/vectors`, which runs the shared vectors through the bindings, had no way to run `announce-data.toml`.
- **Choice:**
  - **`KouneliNetwork.set_announce_data(aspect, data)` and `announces(aspect)`,** taking the aspect as a string, as `subscribe` does.
  - **Their errors are a type of their own, `KouneliAnnounceDataError`,** as sends have `KouneliSendError`: spec §12's cases, plus `InvalidAspect` for a name that isn't valid. `subscribe` refuses such a name with `KouneliError::InvalidInput`, but these methods have one error type each, so the name's refusal joins theirs. A case §12 adds later comes through as `Unsupported` until the bindings learn it.
  - **`KouneliAnnounces`** has `try_recv`, `recv`, `queued` and `dropped`, as `KouneliInbound` does, yielding the record `KouneliHeardAnnounce { destination, identity, emission_time, data }`, with hashes as 16-byte arrays.
  - **`android/vectors` learns the three steps,** mapping the error to the vectors' snake case.
  - **The budget:** the human raised `kouneli-ffi`'s §3 budget to 1,800, leaving room for the bindings to follow §12.
- **What it doesn't cover:** the Android library (`android/kouneli`) adds nothing over the generated Kotlin.
- **Revisit when:** §12 adds an announce data error.

### D128. Room kept for listed peers (ADR 0017 decision 3)

- **Why:** a listener under attack evicts from its most crowded network group (D122), so validators in a crowded cloud range went first, and one waiting to be dialled had no slot it could count on.
- **Choice:**
  - **`TcpConfig::peers`,** a `PeerList` of at most 256 address blocks (`PEERS_MAX`), and **`TcpConfig::kept_slots`,** how many of `max_connections` only listed peers may use. Kept slots are part of the total, not added to it, so D120's count of the interface table is unchanged. With every slot kept, or more, the listener takes listed peers only.
  - **Others never use a kept slot.** An unlisted newcomer that finds the others' slots full evicts as D122 says, among unlisted connections only.
  - **A listed peer's connection is never evicted,** whether it holds a kept slot or a shared one. A listed newcomer that finds every slot full evicts an unlisted connection by D122's rule, counting unlisted connections only, as a newcomer from a group of its own: it gets in whenever any group holds 2 or more, so strangers in its /16 can't keep it out, and it is never worse off than any stranger. Listed peers among themselves are first come, first served.
  - **Listed peers are still within the address and site limits** (D119).
  - **The list's text:** one block per line, `address/prefix` or a bare address for itself, with `#` comments and blank lines skipped. A prefix is 1 to 3 digits and no longer than the address. An address with bits set past its prefix is refused as a likely typo, not masked. Errors name the line. An IPv4 block holds its addresses whether the peer comes as IPv4 or IPv4-mapped IPv6, and no other IPv6 address; `::/0` holds everything.
  - **`TcpConfig` is no longer `Copy`,** since the list is shared behind an `Arc`. The runner and `kounelid` clone it where they reused it, and `kounelid`'s `RunConfig::listen_config` is boxed, as `rnode` is (D121), to keep Clippy's `large_enum_variant` quiet.
  - **A fuzz target,** `peers`, for the parser.
  - **The budget:** the human raised `kouneli-iface`'s §3 budget to 10,000.
- **What it doesn't do:**
  - **`kounelid`'s flags,** `--listen-peers FILE` and `--listen-kept N` (ADR 0017 decision 6), which come in their own change;
  - **protect peers behind a proxy** or other tenants of a listed cloud range, as ADR 0017 says.
- **Revisit when:** `kounelid`'s flags land, or field data shows listed peers crowding each other out.

### D129. Flags for the peer list and kept slots (ADR 0017 decisions 3 and 6)

- **Why:** D128 gave listeners kept slots and a peer list, but `kounelid` had no way to set them, and D121 left these flags for decision 3.
- **Choice:**
  - **`--listen-peers FILE`:** the blocks D128's text lists, for every `--listen`. Their connections are never evicted.
  - **`--listen-kept N`:** that many of each listener's connections kept for them, 1 to `--listen-connections` (16 by default). Above it is refused, not lowered, as other flags are. Giving it equal to `--listen-connections` makes listeners for listed peers only.
  - **They need a `--listen`, and `--listen-kept` needs `--listen-peers`.** A list alone keeps no slot but still shields its peers from eviction. Each is given once.
  - **The file is read while parsing,** so a refused list starts nothing, as with D120's check. Refused:
    - a file that can't be read, isn't a regular file (a FIFO could leave parsing waiting), isn't UTF-8, or is over 64 KiB (`PEERS_FILE_MAX`): `ArgsError::Invalid`;
    - one that lists no block, which is likely a mistake: `ArgsError::Invalid`;
    - a line that isn't a block, or over 256 blocks: `ArgsError::PeerList`, naming the line.
  - **The interface table's check (D120)** is unchanged, since kept slots are part of `--listen-connections`.
  - **The budget:** the human raised `kounelid`'s §3 budget to 7,500.
- **What it doesn't do:** read the file again while running. Changing the list means restarting the daemon.
- **Revisit when:** operators need to change the list without a restart, or two listeners need different lists.

### D130. The reference's interface access codes observed (ADR 0017 decision 5)

- **Why:** ADR 0017 decision 5 builds access codes compatible with the reference's, after observing them from its behaviour and public descriptions, not its code.
- **Choice:**
  - **The rig takes the settings,** and two reference peers ran through the frame proxy in fifteen variations (`interop/ifac_capture.py`, `interop/captures/ifac.jsonl`).
  - **What it showed** is in ADR 0004's "Interface access codes" section:
    - the flag is the top bit of the first byte;
    - a code adds `ifac_size / 8` bytes, 16 by default over TCP;
    - matching settings pass, and any mismatch is dropped silently both ways and logged;
    - the rest of the packet is masked, differently for each packet.
- **What it couldn't show:** how the name and passphrase become the signing key, which bytes are signed, which part of the signature a short code keeps, and how the mask is derived. The manual doesn't say either, and Kouneli can't make or check a code the reference accepts without them. How to fill that gap is the human's decision.
- **Revisit when:** the human chooses how decision 5 proceeds, or the pin moves.

### D131. Interface access codes in kouneli-wire (ADR 0017 decision 5)

- **Why:** decision 5's first part. Interfaces need a codec to seal and open packets with a code before any of them can take one, and `kouneli-iface` may not depend on `kouneli-crypto`, so it goes in `kouneli-wire`, as ADR 0017 says.
- **Choice:**
  - **`AccessCode::new(network_name, passphrase, len)`** derives the keys as ADR 0004's description gives them. It refuses rather than guessing:
    - neither value given: `AccessCodeError::NoSetting`;
    - an empty value, or the text `None`: `Empty`. The reference reads either as not given, so taking it would derive different keys; Kouneli's callers say what they mean instead;
    - a length outside 1 to 64 bytes: `Size`. Defaults per interface type belong to the interfaces.
  - **`seal(packet)`** gives the frame a code interface sends. It refuses packets of two bytes or fewer, over the MTU, or already flagged.
  - **`open(frame)`** gives the packet back once its code checks. It refuses, as the reference drops:
    - a frame of two bytes or fewer, or with nothing after its code: `Short`;
    - no flag: `MissingFlag`;
    - over the MTU plus the code: `TooLong`. The reference allows a packet up to the MTU and the code's length once the code is removed. Kouneli is stricter, as its parser refuses a packet over the MTU anyway;
    - a code that doesn't check: `Invalid`.

    The code is checked by signing again, as the reference does, but compared in constant time.
  - **The keys stay zeroized** behind `Zeroizing`, with the hashes of the name and passphrase too, and `Debug` shows only the length. The hashers' own state and a stack copy of the key as it moves aren't wiped; Rust and the hash library give no way to.
  - **The parser is unchanged:** a packet with the flag is still `UnsupportedFlags`. On an interface with a code, `open` clears the flag first.
  - **Tested against the reference's frames.** `interop/ifac_fixture.py` turns the captures into `tests/fixtures/access-codes.txt`, each frame with what the receiving reference was seen to do:
    - the 45 coded frames it took open and seal back byte for byte, and the 18 announces among them parse;
    - the 15 it dropped are refused for the same reasons.

    A fuzz target, `access`, covers opening and the round trip.
  - **The budget and the spec:** the human's patch adds §6's code format, §7's interfaces and §13's drops, and raises `kouneli-wire`'s §3 budget to 3,000.
- **What it doesn't do yet:** any interface. `kouneli-iface`'s settings and drivers come next, with the reference's default lengths (16 bytes on TCP and UDP, 8 on RNode and KISS), relaying, the MTU allowance and refusal on amateur interfaces, then `kounelid`'s flags.
- **Revisit when:** the pin moves, since the captures and description are 1.6.0's.

### D132. Access codes on TCP and UDP interfaces (ADR 0017 decision 5)

- **Why:** D131's codec, on the interfaces spec §7 lets take a code, starting with the IP ones. Radios are next, in their own change.
- **Choice:**
  - **`Access`** wraps an `AccessCode` in an `Arc`, shared by every connection one setting makes, as a listener's are. Two are equal only if they're the same `Arc`, so `TcpConfig` keeps deriving `PartialEq` without comparing keys.
  - **`TcpConfig::access`** applies to dialled and accepted connections alike. **`open_udp_with`** takes one for a UDP interface; `open_udp` is unchanged. `ACCESS_CODE_LEN_IP` (16) is the reference's default length, for callers to use when the operator sets none.
  - **Sealing in `Interface::send`:** after the MTU check, so the node's queue and relaying stay as they are. Each interface seals with its own code, so a relayed packet leaves with the outgoing interface's code, or none. A packet that already has the flag is refused (`IfaceError::Flagged`).
  - **Opening at the uplink:**
    - `Uplink::deliver` opens before handing up. A frame that fails is dropped and counted in `InterfaceStats::refused_access`: one whose code doesn't check, or a frame without the flag.
    - On an interface without a code, a frame with the flag is dropped and counted the same way. That holds for every interface, `kouneli-ws`'s included, where the node's parser used to refuse it.
  - **Idle time:** a TCP listener's connection is kept from idling only by frames whose code checks. Otherwise junk sealed with any key would hold a slot, which D28 and ADR 0017 set out to stop.
  - **Sizes:**
    - a frame may be the MTU plus its code (spec §6);
    - `FrameDecoder`'s ceiling is the MTU plus 64, and each TCP connection's decoder takes the MTU plus its own code;
    - UDP reads one byte past the longest coded datagram;
    - packets are still at most the MTU once opened. On an interface without a code, a flagged frame over the MTU is dropped as a bad frame, before its flag is seen.
  - **Radios are unchanged:** the RNode session's decoder is pinned at its old bound, and no radio takes a code yet. A radio driver reports each packet it sent back to the node by its bytes (D93), and its airtime depends on the length, so a radio has to seal in the driver, not the queue.
- **What it doesn't do yet:**
  - RNode and KISS codes, 8 bytes by default, refused on amateur interfaces (spec §7);
  - keep junk from holding `kouneli-ws` or Bluetooth connections: both still count any frame, refused or not, as activity, as they did before;
  - the runner and `kounelid` flags;
  - a live check against the reference, which needs the flags.
- **Revisit when:** the radios take codes.

### D133. A pace for announces on interfaces that open

- **Why:** the 2026-12-01 review found that each interface that opens signs a fresh announce of every destination (D44), and each takes an emission time at least one past the last (D58). A TCP listener or the gateway hands the node a connection before reading a byte, so a peer connecting and leaving a few hundred times a second ran the node's emission times days ahead of its clock. That forced the driver to store a time several times a second, holding every frame while it did, and kept a core signing.
- **Choice:**
  - **A pace for these signatures alone:** interfaces that open may sign `OPEN_ANNOUNCE_BURST` (60) fresh announces at once, then one a second. Past it, an interface that opens gets the announce signed last for that destination, from any interface, kept for this. With none kept, it signs anyway.
  - **A pace, not a lead on the clock:** a node whose stored time is ahead of its clock, after a clock stepped back or the old churn, would otherwise reuse announces for as long as the gap lasts.
  - **Cost to a churning peer:** at most a signature a second once the burst is spent. Emission times run at most about a minute ahead of what other announces take, and the driver stores about once a minute, as D58 meant.
  - **Nothing kept goes out stale:**
    - a change to a destination's announce data forgets its kept announce;
    - turning Kouneli mode on or off forgets them all, since its field is in every announce.

    An interface that opens meanwhile signs afresh with what is current.
  - **Nothing else changes:**
    - registering a destination, the periodic announce, Kouneli mode and announce data still sign fresh;
    - every signature still takes from D126's pace;
    - path requests are answered as before (D44), with what was last sent on the interface, so a reused announce answers them too.
- **What it costs, deliberately:**
  - **Reconnecting neighbours can stall.** A peer connecting about once a second keeps the pace spent. Meanwhile a neighbour whose connection dropped and came back gets an announce it may have heard on the old connection. It takes that as a duplicate and keeps its path through the closed interface, so its path request on the new connection is answered with the same duplicate. It recovers at the next periodic announce, up to 10 minutes later.
  - **The first destination gets the only fresh signature.** Past the burst, the destination that sorts first takes each second's signature.
  - **Data changes still starve.** Signatures under churn keep D126's pace for data changes spent, as they did before.
- **What it doesn't do:**
  - read a byte before handing a gateway or listener connection to the node, which would cut what churn can cost;
  - move a Kouneli neighbour's path off a closed interface when the same announce arrives on another. That would make the reused announce harmless to Kouneli neighbours, and is a routing change of its own.
- **Revisit when:** routing moves paths off closed interfaces, or many destinations share one identity.

### D134. A budget for access codes that fail, per TCP connection

- **Why:** the 2026-12-01 review found that checking an access code costs a signature and a key derivation (D131), with no limit on how often. Anyone could connect to a listener with a code and stream short frames with the flag set, about 195 per 4 KiB read, each checked in turn before the reader yields. A few connections could keep the runtime's threads busy.
- **Choice:**
  - **Each TCP connection with a code,** dialled or accepted, may send `FAILED_CODES_BURST` (4) frames whose code fails at once, then one a second. Past that its frames are dropped unchecked and counted in `refused_access`, as frames whose code fails are. This is one of §13's per-interface rate limits on packets, since each TCP connection is an interface.
  - **Only codes that fail spend it.** A peer on the network, whose codes check, is never held back.
  - **Per connection, since a connection carries one peer:** a peer with junk on one connection costs no one else anything. A peer that reconnects for a fresh budget pays a TCP handshake for each 4 checks, and the listener's limits per address and site still hold.
  - **Not UDP:** a broadcast domain is shared, and two networks with different codes may share it, which is what codes are for (ADR 0017). A budget there, shared or per source address, would let one network's traffic, or a forger spoofing addresses, starve the other's. A UDP reader checks one datagram per receive, and Tokio's cooperative budget makes it yield after at most 128, so other tasks keep getting turns. The node's runtime may have one thread (`NodeThread`), so a flood of sealed junk still costs that thread most of its time and slows the node, but it can't stall it.
  - **The numbers are *provisional*.**
- **What it doesn't do:**
  - bound a UDP interface's checks, which can slow the node but not stall it;
  - limit how often a peer reconnects for a fresh budget, which ADR 0017's listeners don't;
  - close a connection whose codes keep failing. Spec §13 says the sender isn't told, so the connection stays until it idles out (an accepted one) or the peer closes it.
- **Revisit when:** radios take codes, whose airtime already bounds how often a frame arrives, or a field test shows UDP checks costing too much.

### D135. Browsers' announces stay off radios (spec §7, ADR 0014)

- **Why:** spec §7 says a gateway relays browsers' announces onto its IP interfaces, not its radio interfaces. D116 and D117 left this for later, and the 2026-12-01 review found it unbuilt while the gateway is: a gateway with a radio spent its airtime relaying every browser that came and went.
- **Choice:**
  - **Routing knows which interfaces are radios.** `Router::mark_radio` and `Engine::mark_radio` mark an open interface, and closing it forgets the mark, as with the gateway's (D117). Reopening an open interface keeps it, as does switching relaying off and on.
  - **A browser's announce is one whose first copy arrived on a gateway interface.** Its relay skips radios and still goes onto every other interface, browsers' included. Announces from anywhere else reach radios as before.
  - **A browser can't keep others' announces off radios.** A gateway client could replay another node's announce before the real copy arrives, and the real copy would then be a duplicate, never relayed. So on a transport node, a path set by a browser's announce owes the radios a relay. The first copy of the same announce from outside the gateway, while the path is live, pays it: the copy kept to answer path requests with (D45) is relayed onto radios only, and the path owes nothing more. A path response from outside doesn't pay, since it answers one requester; the broadcast copy after it does. A shorter copy pays with the kept copy too, since its own hops are no one's to pass on (D21).
  - **The runner marks radios as it opens them,** before they take a frame, and closes one it can't mark. `InterfaceKind::is_radio` says which kinds are: RNode, KISS and Bluetooth. ADR 0014 names LoRa and Bluetooth; KISS radios are packet radios too. Its match lists every kind, so a new one has to decide.
- **Unchanged, though browsers drive them:**
  - **Path requests for a browser's destination are still answered on any interface,** a radio's included, since one answer goes to one requester (§7). On a radio that answer is the first its neighbours hear of the browser's announce, so D45's reasoning, that a neighbour takes it as a duplicate, doesn't hold there. It takes from the browser identity's announce rate at those neighbours instead.
  - **Browsers' path requests are still passed on, radios included** (D46). The spec limits only announces.
- **What it doesn't do:**
  - keep off radios a browser's announce that another gateway relayed to this node over IP. That arrives on an ordinary interface, and nothing in it says a browser made it;
  - observe the reference's access-point interface mode, which ADR 0014 lists to observe. This rule is Kouneli's own, from §7.
- **Since D136:** a browser's path response, like anyone's, owes the relay it skipped, and a broadcast copy from a browser pays all but radios.
- **Revisit when:** a radio interface kind is added, or gateways peer with each other.

### D136. A copy sent first doesn't stop an announce at this node

- **Why:** an announce's hops and context aren't signed (spec §8). A copy marked as a path response, or with its hops raised to 128, sets a path when it arrives first but isn't relayed (D44, D21). The real copy that follows is then a duplicate or a shorter copy, and wasn't relayed either. So any neighbour, a browser on the gateway included, could stop another node's announce at this node, at the cost of one announce it was already allowed. D44 judged this nothing new, since raising hops did the same; D135 found it again for browsers.
- **Choice:**
  - **A path set by a copy that isn't relayed owes the relay.** On a transport node, a path set by a path response, or by a copy whose next hop would pass 128, is owed a relay everywhere. This generalises D135's debt to radios.
  - **The first broadcast copy pays it.** The first copy of the same announce, with the same random part, that isn't a path response and arrives while the path is live is relayed once, with its own hops plus one, as it would have been had it come first. It is kept to answer path requests with (D45). A shorter copy pays too: after a copy at 128 hops, every other copy is shorter.
  - **Browsers as in D135.** A broadcast copy from the gateway pays all but radios. The radios are then owed the copy the others got, or, once that is no longer kept, the copy that pays them.
  - **An end node pays nothing.** Switching relaying off leaves debts in the table, but nothing is relayed for them until it is on again (D21).
  - **A Shortened path response no longer settles the radios' debt.** D135 cleared it when a shorter copy came from outside the gateway, even a path response, which pays nothing. The path now keeps what is still owed.
- **What it costs:** at most one relay per announce that set a path, as when its broadcast copy arrives first. A node that learned a path from a path response it asked for now relays the broadcast copy if it hears it later; before, it didn't.
- **What it doesn't do:**
  - **Stop inflated hops limiting an announce's reach.** A copy at 127 hops sets a path and is relayed at 128, so it goes one node further, and the real copy after it is shorter, which isn't relayed (D21). A copy at 128 − k hops cuts the reach to about k nodes. Relaying shorter copies would undo this, but would pass on hop counts anyone can understate; it belongs with how shorter copies move paths.
  - **Tell an echo of the node's own relay from a copy from elsewhere** (from D135). A browser's announce relayed onto a shared medium, or round a loop of peers, may come back relayed by a neighbour and pay the radios. Nothing in the copy says it went through this node.
  - **Pay once the path has gone.** A path that expired, or was pushed out of the table, owes nothing, and a later copy of an announce already seen is a duplicate. A copy at the hop limit doesn't pay either, and leaves the debt for the next.
  - **Leave out the interface the path came from.** The paid copy goes wherever a fresh relay would, so a neighbour that sent the path response over a point-to-point link may get the broadcast copy back.
  - **Match the reference,** which may never relay a copy after a path response (*observe*).
- **Revisit when:** shorter copies are relayed or charged, or the interop rig shows how the reference's transport nodes treat copies after a path response.

### D137. Transfers over links (D32 revisited)

- **Why:** the user asked to wire up chunked transfers as D32 kept them. Later decisions changed D32's ground:
  - links go anywhere a path goes (D42), and survive a path that moves (D86);
  - receipts carry delivery status (D61);
  - link retries go in their messages' class (D60).
- **Choice:**
  - **The API (§12, a protected change).**
    - `Network::send_transfer(to, class, payload, urgency)` returns a `SendReceipt`. Its default body returns `Unsupported`, so other implementations of `Network` keep building.
    - `Urgency` is `Normal` (the default) or `Necessary`, in `kouneli-types`, `#[non_exhaustive]`.
    - A payload holds up to 8 MiB less one byte: on the link it opens with its class byte (D29), and `kouneli-transfer` takes at most 8 MiB. Above that the call returns `PayloadTooLarge { max }`. Any smaller payload is allowed too, so an application needn't pick a call by size.
    - It arrives whole on the destination's stream, in its class, as one message.
  - **Where it goes.**
    - It travels on the link this node opens to the destination (D31), wherever a path leads (D42). If no link is open, the node starts one and the transfer waits for it.
    - It returns `NoPath` without a path, as `send` does.
    - It returns `NotPermitted` in three cases:
      - the node doesn't open links (`open_links`);
      - the path's interface may not carry encryption (§7);
      - the interface's bitrate is under 1 Mbit/s and the urgency is `Normal` (§13), or a link already open to the destination is on such an interface. D86 leaves a link where it is when the path moves, and the transfer would go on it.
    - A link that can't be started, or fails to open, settles the receipt `Unconfirmed`, and the destination's next transfer starts its own. One failure ends only the one transfer.
    - A transfer waiting behind others is checked again when it starts. One whose link is on a slow interface, and isn't necessary, ends `Unconfirmed`.
    - These are checked when the call is made. A path that moves during a transfer doesn't stop it.
  - **Order and limits.**
    - One transfer is in progress per link. Each destination's transfers go one at a time, in the order sent.
    - The node holds, waiting or in progress, at most 4 transfers or 8 MiB per destination, and 32 or 32 MiB in all. These mirror the receiver's limits (D8). Past them the call returns `QueueFull` for the class.
    - The node copies the payload behind its class byte, through fallible allocation, so it holds at most 32 MiB of transfers.
  - **Frames.**
    - A transfer's start and chunk frames go in its class.
    - `kouneli-node`'s classifier can't read a chunk's class from its bytes, so `kouneli-link` gains a send that takes its tag from the caller (`LinkTable::send_tagged`). Retries then follow D60 unchanged.
    - Frames go only when the class queue has room and the link's window (8) does. *Changed by D146: a transfer leaves two of the window's places for messages.* *Changed by D147: the link's window, up to 64, less those two.* The node moves each transfer on whenever frames are taken, on each tick, and when it is sent. A frame the window refuses is held and sent first next time.
    - Application messages to the same destination share the window, and go as single packets while it is full, as they do now.
  - **Sequence numbers.**
    - A transfer of n bytes takes 1 + ⌈n / 404⌉ of the link's numbers. A link carries 65,536, so a fresh one holds at least three of the largest transfers.
    - A transfer starts only if the link has enough left, which `LinkTable::next_sequence` tells. Otherwise it waits until nothing on that link awaits an acknowledgement. The node then closes the link and opens another.
    - Messages sent on the link meanwhile take numbers too. A link that runs out mid-transfer closes, and the transfer ends `Unconfirmed`.
  - **Receiving.**
    - The link's responder feeds start, chunk and abort frames to a `Reassembly` keyed by the link (D26).
    - A finished transfer goes to the destination's stream like a message. Its bytes count against the inbound total (D8), so one larger than the room left there is dropped as a full stream would drop it. That room is 8 MiB at most, and is configured per node.
    - The responder answers on the link with a refusal for each transfer refused or dropped, stalls included. The node calls `poll` on each tick and `drop_peer` when the link closes, and `Reassembly::next_deadline` joins the node's next wake.
  - **A new frame, 0x05 *received*, by ID.**
    - The responder sends it once a transfer's payload checks, whether or not a stream took it, as D61's acknowledgement does for a message. *Changed by D138: only once a stream took it, and a refusal otherwise.*
    - It, a refusal and an abort go untagged, in `control`. At most one goes back per frame received, never more. A peer sending chunks for IDs already refused or finished gets a refusal for each, within the link's window.
    - It is needed because an acknowledgement of the last chunk can arrive before a refusal of the transfer's start, so acknowledgements alone would settle a refused transfer `Delivered`.
  - **The initiator** delivers nothing from a link still (D31). It reads only *received* and refusals for its own transfers, and ignores anything else.
  - **Receipts.**
    - `Delivered` on *received*.
    - `Unconfirmed` in four cases:
      - on a refusal;
      - when the link closes or fails to establish first;
      - when no answer comes within 120 seconds (`STALL_US`) of the last frame going to the link, so a lost or unsent answer doesn't hold up the destination's next transfer;
      - once started, when it has taken longer than a receiver allows (D26): 120 seconds plus its size at 512 bytes a second, so a receiver that trickles acknowledgements can't hold the node's transfers for ever;
      - when the node stops.
    - Only an answer naming the transfer in progress on that link counts.
    - The resolver lives with the transfer, so dropping a transfer settles it (D61).
  - **Aborts.** Nothing cancels a transfer yet, so the node sends none. A closed link drops the transfer at both ends.
- **What it doesn't do:**
  - **Hold or retry.** Transfers take no `SendOptions` and aren't kept across restarts. A dropped transfer goes again only if the application sends it again, from the start (D26).
  - **Resume or interleave.** A long transfer holds up later ones to the same destination. Other destinations' transfers run on their own links, and other classes still go by their shares (D70).
  - **Fairness at the receiver** beyond D26's per-link limits: a peer with several links can reserve more.
  - **Groups.** There is no `send_group` for transfers.
  - **Interop.** The reference's own transfer protocol isn't spoken (D26).
  - **Spare the receiver's stream.** A transfer near 8 MiB needs nearly the whole inbound total free, so a busy receiver drops it after it has all arrived. The sender's receipt still reads `Delivered`, as for a message a full stream drops (D61). *Changed by D138: the receiver refuses it, and the receipt reads `Unconfirmed`.*
- **Revisit when:** Ithrane's state sync measures transfers; applications need cancelling or resuming; or links identify their initiator, which would key reassembly by peer (D25, D26).

### D138. A message dropped as it arrives isn't reported delivered

- **Why:** spec §12 says `Delivered` means the destination's node accepted the message for its application. But `Inboxes::deliver` said only whether a stream existed, so a node proved a message that its own full stream had just dropped, and answered *received* for a transfer no stream took (D137). The sender then had no reason to send again, and a held message (D77) was given up as delivered.
- **Choice:**
  - **`deliver` says whether the message was queued.** It is false when no stream has the destination, when the node has closed, and when the arriving message is the one §12's rule drops. Which message is dropped doesn't change.
  - **Single packets** are proven only when queued. A held message whose attempt was dropped stays held, and goes again on the recipient's next newer announce, about 10 minutes later (ADR 0012).
  - **Group packets** are proven only when the stream of the destination the proof speaks for, the node's lowest expected one in the group, took the message. This matches §11, where a member proves a group packet as a single packet is proven. Otherwise the sender sends a copy at the deadline.
  - **Transfers** are answered *received* only when queued, and refused otherwise, `ami.node`'s included. The wire doesn't change: *refuse* is D26's.
  - **Order.** A link's messages and finished transfers go to the streams in the order they arrived, as before. The answer follows each delivery.
  - **The spec (a protected change).** §12 said a transfer's receipt is `Delivered` once the destination's node has the payload and has checked it. The human's patch adds that its stream has taken it.
- **What it costs:**
  - **On air.** A group member with a full stream, or none, proves nothing, so the sender's copy follows, and the member isn't expected again until it accepts the key again (D93). One that stays that way can cost a key message, an acceptance and a wasted slot about once an hour while group sends go on.
  - **What a peer can learn.** An answer now depends on the room left, so a peer can tell whether a stream is full, and by sending transfers of different sizes about how many bytes the node has free, other streams' use included. Each try costs it the whole payload.
- **What it doesn't do:**
  - **Cover link messages.** `kouneli-link` acknowledges a message before the node reads its class, and may hold it behind a gap meanwhile. A link message a full stream drops therefore still reads `Delivered`. That includes a held message's attempt, and a group send's copy to a member no group packet covers, when a link to the recipient is open. Holding the acknowledgement back would close the links of an application that reads slowly, after five tries; a refusal of its own needs a new frame, and receipts that wait for it.
  - **Say a message stays queued.** One proven may still be displaced by a later message of its class or a higher one (§12), before the application reads it.
  - **Let a stream displace another's messages.** An earlier draft let a higher class make room in the total by dropping lower classes from other streams. A sender chooses its message's class (D9), so anyone who reached one stream could have emptied the rest.
- **Alternatives:** proving first and documenting the loss, as D61 and D137 did, which leaves senders no way to tell.
- **Revisit when:** an application needs link messages' receipts to say the same, or sending copies to members with full streams costs too much air on real radios.

### D139. The browser node's first step, and its tests in WebAssembly (ADR 0014)

- **Why:** Phase 3 item 13's browser side. ADR 0014 has a browser run its own node, `kouneli-wasm`, connected to a gateway over a WebSocket, with its tests run in a browser or a WebAssembly runtime. The engine builds for WebAssembly since PR 204.
- **Choice:**
  - **The crate,** with the §3 row ADR 0014 gave it (the human's patch): `BrowserNode`, which starts a node with an identity for this page load, and `BrowserNetwork`, the §12 API for Rust code compiled to WebAssembly.
  - **The driver** feeds the engine what the connection heard, opens a new connection, runs the timers and hands frames over, as `kouneli-runner`'s does, through the engine's own rules (D112). It waits on the page's event loop: woken by sends, by the connection's callbacks, or by its one timer, which is moved only to an earlier time, so at most one browser timer is armed. No Tokio runtime: `check-arch` keeps Tokio out but for `kouneli-core`'s `sync`.
  - **No calling back.** The driver holds the engine's lock while it feeds the engine and hands frames over, and locking it again on the same thread aborts WebAssembly. So a connection, and anything that reads the streams, such as the JavaScript bindings, must never call into the node synchronously: they raise the signal or queue work for later.
  - **The clock** is `performance.now()`, never going back; the Unix time for emission times comes from `Date.now()` (D58). Each page load has new keys, so no emission time is stored.
  - **One connection at a time.** `connect(url)` replaces the one open once the new one has opened; if the new one fails, the old one stays, with its paths and links. Only an open connection is an interface in the engine, so nothing waits on one still opening. One that closes isn't made again: the page watches `connection()` and calls `connect` again, and the node announces on the new one.
  - **The WebSocket** takes binary messages of at most the MTU. A text or larger one closes it, as the gateway's side does. It keeps 256 packets for the driver and counts any more it drops; frames wait in the engine while the browser buffers 8,000 bytes or more. A browser has no limit on a message's size, so a hostile gateway can make the page buffer a large message before it is refused: ADR 0014's "nothing larger is buffered" holds only at the gateway.
  - **The driver runs natively too,** so most of its tests are ordinary ones against a gateway engine. The rest run in WebAssembly under Node with `wasm-bindgen-test` (`just wasm-test`).
  - **The test dependency,** approved by the human on 2026-12-17: `wasm-bindgen-test` 0.3, a dev-dependency of `kouneli-wasm` for `wasm32` only, and the `wasm-bindgen-cli` tool at the lockfile's `wasm-bindgen` version. It brings `cast`, `num-traits`, `libm`, `nu-ansi-term` and `oorandom`, approved for those tests only. `minicov`, and `cc` with it, sit in the lockfile behind an unstable coverage flag and aren't built.
- **What it doesn't do yet** (ADR 0014's next steps): the JavaScript bindings and the API vectors through them, with a promise for a connection opening or closing; keys kept in IndexedDB, with the Web Lock; a browser node reaching a node through `kounelid`'s gateway, end to end.
- **What it costs:**
  - **Hidden tabs.** Browsers slow timers in a background tab to once a second or less, so the node's timers, such as link keep-alives and announces, run late there. Packets from the gateway still wake it.
  - **The budget.** The crate is about 1,600 of its 2,000 lines. The JavaScript bindings for all of §12, the kept keys and the vectors won't fit in the rest: they need a raised budget or a bindings crate of their own, the human's call before that step.
  - **Two small duplications.** The wait, the sooner of the next timer and the engine's look-again time, is written here and in `kouneli-runner`; and a WebSocket's bit rate here and in `kouneli-iface`. Both could move into `kouneli-node` and `kouneli-types`.
- **Alternatives:** testing the browser code only by hand in a page, which leaves the driver's waiting, the clock and the WebSocket unchecked; or a Tokio-free copy of `kouneli-runner`'s driver, which would duplicate what the engine's rules now share.
- **Revisit when:** a page needs more than one gateway at a time, or reconnecting by itself; or a third driver needs the wait rule.

### D140. The browser node's JavaScript bindings, in a crate of their own (ADR 0014)

- **Why:** ADR 0014 step B. D139 left `kouneli-wasm` about 400 lines short for JavaScript bindings over all of §12, and the human chose a crate of their own over a raised budget.
- **Choice:**
  - **`kouneli-js`,** with its own §3 row and deny-policy entry (the human's patch): budget 1,500, depending on types, core and `kouneli-wasm`. `check-arch` allows the browser crates there and in `kouneli-wasm` only. It depends on `kouneli-wasm` by path, so the root manifest is unchanged. `kouneli-wasm` stays the node and the Rust `Network`.
  - **The classes,** written by `wasm-bindgen`: `KouneliNode` (`start`, `network`, `register`, `connect`, `connection`, `knowsPath`, `status`, `isStopped`, `shutdown`), `KouneliNetwork` (§12), `KouneliReceipt`, `KouneliGroupReceipt`, `KouneliInbound` and `KouneliAnnounces`. They are named as `kouneli-ffi`'s are, which also keeps them off the browser's own `Node`. They follow `kouneli-ffi`'s, less what a browser can't do (listening, dialling, UDP, Bluetooth, relaying), and, as there, no chunked transfer yet.
  - **Values.** Hashes, payloads and data must be `Uint8Array`s, copied into an array of the bindings' own before they are read; numbers must be whole, from 0 to 2^53 - 1. Anything else fails with `invalid_input`, where `wasm-bindgen` alone would wrap an array's numbers, read a string as zeros, or throw. A payload past the destination's limit isn't copied. Classes and delivery states are lowercase strings, as §11 and the vectors write them; counts and times are numbers.
  - **Errors** are `Error`s named `KouneliError` with a `kind` in the vectors' snake case and, where §12 gives one, `max` or `class`. Beside §12's kinds: `invalid_input`, `invalid_aspect`, `url`, `no_ids`, and `no_clock`, `random` and `config` from `start`. A call that returns a promise rejects rather than throws, for any argument a page can pass but a hostile object.
  - **Promises** for `send`, `sendWith`, `sendGroup`, each stream's `recv` and each receipt's `delivered`. They resolve from `wasm-bindgen`'s own task queue, never inside the driver's step, which keeps D139's rule against calling back.
  - **Lifetime.** `wasm-bindgen`'s JavaScript frees an object when it is collected, and a freed node stops. So the network, and each stream and receipt, holds the node: it runs while any of them is held, and stops on `shutdown()` or once all of them are freed or collected. A stopped node clears its timer, so a page, or a Node script, can end.
  - **Tests.** The conversion rules natively. The bindings through the JavaScript `wasm-bindgen` writes, under Node's own test runner (`just js-test`): two nodes joined by a pipe, through every class, with bad arguments of each type. Node has no WebSocket server, so the pipe, `KouneliNode.join`, comes with a `pipe` feature of both crates. `wasm-check` lints the crate without it, which is how a release build is made; nothing stops a build turning it on.
- **The API vectors move to step D,** by choice. A browser node keeps one connection, so the cases of three nodes or more can meet only through a gateway. Most cases need two nodes and could run through the pipe now, but one runner through `kounelid`'s gateway, end to end, tests all of them in the way a page will meet other nodes.
- **Not yet:** a promise for a connection opening or closing (the page reads `connection`); TypeScript types for the objects returned and the arguments (`any`), beyond the class and method names `wasm-bindgen` writes; a package for npm.
- **Alternatives:** raising `kouneli-wasm`'s budget, which keeps one crate but mixes the node's driver with a language's bindings; or the vectors through a hub node inside the test, which would be a second driver written only for tests.
- **Revisit when:** a page needs the bindings from npm, or step D's vectors find a shape that suits a page better.

### D141. Kept identities in the browser, and their tests in Chrome (ADR 0014)

- **Why:** ADR 0014 step C. Decision 5 lets a page keep its identity in the origin's IndexedDB, with the emission time beside it (§8), stored before each announce, and one tab at a time running it under a Web Lock.
- **Choice:**
  - **`BrowserNode::start_kept(name, wait, inbound)`,** and `KouneliNode.startKept(name, { wait, inboundCapacity })` in `kouneli-js`. A page may keep several identities, each under a name of 1 to 64 bytes with no control character.
  - **The order:** the Web Lock first, then the last emission time read, then the keys read, or made and stored. Only the lock's holder reads or writes, so no two tabs make keys for one name, and a malformed time makes no keys. Without `wait` a held identity fails at once with `Held`; with it the start waits. A caller that stops waiting lets go of the lock even if the browser grants it later.
  - **Storage:** a database `kouneli.identities`, a name another library is unlikely to use, version 1, with two object stores, `keys` and `emission`, keyed by the name. The keys are the 64 secret bytes as a `Uint8Array`. The emission time is decimal digits in a string, as the runner's file holds it, so no float rounds it. When another tab deletes or upgrades the database, the node closes its connection rather than hold that up; its writes then fail, and its announces wait.
  - **Emission times.** The engine holds frames while a time past the one stored is in use (D58). After each step the driver starts writing the time the engine asks for, unless a write is in flight or one failed within `EMISSION_RETRY`, and on success tells the engine, which lets the frames go. Writes ask for strict durability, so they are done once flushed, in a browser that honours it. `web-sys` offers that option, and Web Locks, only behind an unstable flag that would need a protected build setting, so both are called by name. A browser that doesn't know the option ignores it. `emission_writes_failed` counts failures.
  - **Release.** A stopped node lets go of the lock once any write in flight is done, so the next holder never reads a time that a late write then overwrites. The browser lets go when the page closes.
  - **Nothing is replaced.** Keys that aren't 64 bytes, or a time that isn't digits up to 2^40 - 1, give `Malformed` and stay as they are, as the runner's files do (D10, D58).
  - **Persistent storage.** Unless the origin has it already, the node asks for it, without waiting, since a browser may ask the user first; `storage_persisted` gives the answer once there is one.
  - **Errors:** `StartError` gains `Name`, `NoStorage` (no IndexedDB or Web Locks, as in Node), `Held`, `Storage` and `Malformed`, which `kouneli-js` gives the kinds `invalid_name`, `no_storage`, `held`, `storage` and `malformed`.
  - **Tests.** The name and time rules natively. IndexedDB and Web Locks in headless Chrome through chromedriver, as the human chose on 2026-12-18 (`just browser-test`, `kouneli-wasm`'s `browser` test, which needs the `pipe` feature):
    - an identity back after a restart;
    - one holder at a time, and a waiter that starts only once the holder stops;
    - bad names;
    - malformed records reported and left;
    - no announce while another transaction holds the write of its time back, then the time stored ahead of it, and resumed past the stored one after a restart;
    - with the database deleted under the node, no announce, and failed writes counted and tried again.

    Under Node, that `startKept` rejects with `no_storage` once its arguments are checked. The recipe unsets other browsers' drivers, which the runner would try first, and fails unless the tests ran in Chrome and some passed.
  - **The budget.** `kouneli-wasm` is 2,473 lines with the browser tests. The human's patch raises its §3 budget from 2,000 to 2,600, since keys and emission times in browser storage are in its row; step D's test may need some of the rest.
- **Not yet:**
  - a stored identity can't be deleted through the API;
  - a waiting start can't be cancelled, except by dropping it;
  - Firefox, Safari and workers aren't tested;
  - a browser that ignores strict durability may lose the last time stored in a power cut, and then repeat times after it (§8);
  - a script that steals the lock (`steal: true`) leaves the old node running beside the new one. Any script on the origin can read the keys anyway (ADR 0014).
- **Alternatives:** a crate of its own for storage, which `BrowserNode` would depend on anyway, for about 400 lines; `web-sys`'s unstable APIs through a build flag in `.cargo/config.toml`, which `check-lints` refuses; the time as a number, which needs a float conversion and a cast exception.
- **Revisit when:** `web-sys` makes Web Locks and the durability option stable, or Ithrane's light client decides how it keeps keys.

### D142. The API vectors through browser nodes and `kounelid`'s gateway, with one runner for every backend (ADR 0014)

- **Why:** ADR 0014 step D (D140). The vectors' runner lived in `kouneli-runner`'s tests, where a browser test can't reach it, and it blocked between steps, which a page can't do.
- **Choice:**
  - **`kouneli-vectors`,** a dev-only crate, as the human chose on 2026-12-18. It has its own §3 row and deny-policy entry, and `toml` there (the human's patch), with a budget of 1,800. It depends on core; its row lists `kouneli-wasm` too, which only its browser test uses, since `check-arch` reads a row's dependencies as any kind. It holds the vectors' model, their parser and one runner. The six files are built in with `include_str!`, so a runner in WebAssembly needs no file system, and a test checks that they are every file in the directory, byte for byte.
  - **One runner, async where it waits.** A backend gives a `Harness`, and `run` returns the first mismatch as an error, naming the case and step, rather than panicking. Only `destination`, which waits until every other node knows the new path, and `settle` return futures. The simulator and the TCP nodes block inside them and are driven by `ready`, a single poll; the browser's await timers. Subscribing no longer registers inside the harness: the runner asks for the destination after it.
  - **`kouneli-runner`'s vector tests** keep their two harnesses and use the shared runner, which also drops its `toml` dev-dependency. `check-arch` lets any crate use `kouneli-vectors` in its tests, as it does `kouneli-sim`, and `check-release-deps` counts it as test-only.
  - **The browser test.** `kouneli-vectors`' `browser` test, in headless Chrome: each case's nodes are `BrowserNode`s, each with one WebSocket to a real `kounelid run --transport --gateway`, which relays between them, so the cases of three nodes run as well. Node's WebSocket sends no `Origin`, which the gateway refuses, so this needs a browser; the test page is on 127.0.0.1, which the gateway allows by default. One test per vector file, and a test that every file has one. Between cases the nodes stop and their connections close, keeping within the gateway's connection cap.
  - **Settling** is every node's traffic counts unchanged for 500 ms, with every connection still open and nothing lost on it or dropped as it arrived, checked before and after each settle and at the end of each case; a closed connection would still the counts too, and let an expectation of nothing pass untested. The TCP harness matches messages sent with those received over each connection, which a relay between the nodes doesn't keep, and a node's own receipts can't say, since held messages and those dropped as they arrive stay pending.
  - **`just vectors-browser-test`** (in `check`) builds `kounelid`, picks a free port, and for each vector file starts a gateway with a fresh data directory, runs that file's test against it, and stops it. A fresh gateway for each file keeps the cases within the gateway's shared budget for new paths (D117) as the vectors grow; all six against one gateway also pass, in about 20 s. The URL reaches the test at build time, in `KOUNELI_GATEWAY`.
  - **Checked by breaking it:** a harness that loses messages after the first fails the `groups` and `inbound-bounded` files.
- **Not yet:** the vectors through `kouneli-js`; Firefox and Safari; a gateway behind TLS (`wss://`); frames the gateway itself drops aren't counted by the test, which sees only the browser side.
- **The vectors' README** says a case's nodes may meet through one relay, as browser nodes do (the human's patch).
- **Alternatives:** a copy of the runner in the browser test, which would drift from the native one; the vectors as JSON (`cargo xtask vectors-json`, which the Kotlin runner reads), which leaves a runner to write again in the test; one gateway for all files, as above; settling on receipts, as above.
- **Revisit when:** an application wants the runner against its own `Network`, which can depend on `kouneli-vectors` in its tests already, or a vector needs a step the browser can't take.

### D143. The licence, and a first alpha release

- **Why:** the repository is public with no licence file, so nobody has clear permission to use it, and the human asked for a first release on 2026-12-19.
- **Choice:**
  - **Apache-2.0 OR MIT,** spec §17's default, which every workspace crate already declared. It is the usual choice for Rust libraries, and Apache-2.0 adds a patent grant. `LICENSE-APACHE` and `LICENSE-MIT` are at the root, copyright "The Kouneli contributors".
  - **`v0.1.0-alpha.1`,** a pre-release on GitHub, source only. The workspace's version follows it (the human's patch). `publish = false` stays, so nothing goes to crates.io.
  - **`docs/provenance.md`** says where Kouneli's knowledge of the protocol comes from, and lists every part for which the records say the reference's source was read. Spec §4 asks for observed behaviour and public descriptions only, so each of those went past it, for a description rather than for code.
- **The Reticulum licence review (Phase 1 item 2) is still the human's.** Phase 1 item 2 asks for it before a public release. `provenance.md` gives it the facts; it is not a legal opinion. **The human decided on 2026-12-19 to publish `v0.1.0-alpha.1` without it.** The release notes say that no lawyer has reviewed where the source was read. The review is still owed, and comes before any release after this one or any package or binary, unless the human decides otherwise here.
- **Not yet:** crates.io, npm and Maven packages; binaries, which need the notices of the crates built into them; a security contact.
- **Alternatives:** GPL, which would generally put an application that links Kouneli in-process, as Ithrane does, under the GPL when it is distributed; MIT alone, which has no patent grant.
- **Revisit when:** the licence review finds something, or a package or binary is to be published.

### D144. Kouneli is its own network, and stops following Reticulum (ADR 0019)

- **Why:** `rns` 1.6.2, out since 2026-12-02, drops traffic without stamps, by its release notes. Following it takes proof of work, and a computation we found no public description of, for a public network of about 840 listed nodes that Ithrane doesn't need. The human asked on 2026-12-19 whether it was worth supporting.
- **Choice (the human's):** ADR 0019. Kouneli doesn't follow releases after 1.6.0, makes no stamps and doesn't promise to work with Reticulum. The wire format stays until something needs a change. The pin, the interop tests and the known answers stay as a check of Kouneli's code. The reference's source isn't read again.
- **Access codes:** matching the reference's is no longer the aim. An agent proposes Kouneli's own before radios and `kounelid` take them.
- **Takes effect** in the spec with the human's §1, §4, §6 and §7 patch. No code changes.
- **Revisit when:** an application needs Reticulum's network.

### D145. The crypto crates move up a generation, for RUSTSEC-2026-0620

- **Why:** `curve25519-dalek` below 5.1.0 can compute wrong scalar multiplications on its AVX-512 backend. At 4.1.3 that takes a nightly Rust build, which the fuzz crates use, and a CPU with AVX-512 IFMA. The advisory's worst case for `ed25519-dalek` is refusing a valid signature; `x25519-dalek` isn't affected. The fix exists only in the 5.x line.
- **Choice:**
  - **Versions:** `ed25519-dalek` 3 and `x25519-dalek` 3, on `curve25519-dalek` 5.1; `sha2` and `sha1` 0.11, `hmac` and `hkdf` 0.13, on `digest` 0.11; `aes` 0.9 and `cbc` 0.2, on `cipher` 0.5. `getrandom` stays at 0.2. The curve crates alone can't move: they need `digest` 0.11, and two versions of a crate are denied.
  - **`curve25519-dalek` below 5.1.0 is banned.** The dalek 3 crates accept 5.0.0, which can use the faulty backend on stable Rust too.
  - **New in the graph:** `hybrid-array` in place of `generic-array`, `ctutils` with `cmov`, and `cpubits`. `version_check` and `zeroize_derive` leave it.
- **Behaviour.** Verification stays strict and cofactorless (D3), and its source is unchanged. A throwaway program, not kept, ran the old and new dalek crates side by side with no difference: 305,008 cases on the 64-bit backend, and 125,008 on the 32-bit one, many of them the same. They cover honest and altered signatures, S + L, mixed-order keys and R, small-order and non-canonical encodings, and X25519 with low-order and non-canonical keys. Both ran on an ARM Mac, so the AVX2 backend that x86_64 uses was not compared. The hash, HMAC, HKDF and AES crates were checked by the published vectors and the reference's known answers only. Tests now also pin mixed-order keys, and that X25519 ignores a key's top bit.
- **Different code on ARM.** `aes` 0.9 and `sha2` 0.11 pick the CPU's AES and SHA instructions on 64-bit ARM, so Android phones and Raspberry Pi relays may run other code than before.
- **Wiping, partly regained.** With their `zeroize` features on, the hashes now wipe their state and block buffers when dropped. Source reading shows these still left in freed stack memory, and the list may not be complete: Ed25519's expanded key (the hash of the seed) and nonce scalar, HMAC's key XORed with the pads, HKDF's pseudorandom key and output blocks, the hash functions' working copies of a block, and copies made as values move. Each gives its secret away, so D35's accepted departure from spec §9 stands, and so does `docs/running-kounelid.md`'s advice on core dumps and swap.
- **Ithrane** can't re-pin Kouneli past this until its own crypto crates move too, since it denies duplicate versions. `ed25519-zebra` 5.0.1, its consensus verifier, is on the new generation. `fips205`, its post-quantum key generation, isn't in any release (0.5.0 is the newest). RustCrypto's `slh-dsa` 0.2.0 is, and Ithrane passed it over only because it was on this generation. Each swap needs its own review there. The human decided on 2026-12-19 not to hold this for Ithrane, which stays on an earlier Kouneli, without its later fixes, until then.
- **Revisit when:** one of these crates has an advisory, or the Phase 4 external review asks for a change.

### D146. Fair shares between transfers, and room for votes beside them (ADR 0020, part 1)

- **Why:** Ithrane fetches a cut-off zone's blocks as transfers before the zone is paid (its D-56). A review of its move to Kouneli found two holes, and tests here showed them on main at 98796ea:
  - **A stranger could block every incoming transfer.** Reassembly reserves a transfer's stated size when its start arrives, and its limits are per link. Four links stating 8 MiB each took all 32 MiB, and one byte every two minutes held it for about 4.6 hours. Eight links with four tiny transfers took all 32 places.
  - **A vote could be lost beside a transfer.** A transfer fills its link's window of 8, so a message to the same destination went as a single packet. On the receiver the transfer's link had claimed the budget, the vote's flow had been quiet, and the single packet was refused and never sent again. One of seven votes was lost in the test.
- **Choice:**
  - **Fair shares (`kouneli-transfer`).** A start that doesn't fit may drop transfers from links over their fair share: the place and byte limits over the links with a transfer in progress, the newcomer counted. The newcomer must stay within its own share, or it is refused as before. The link furthest over its share of what is short loses its transfer with the fewest bytes received, the newest of those, and its sender is refused. A link at or under its share is never dropped from, and a link holding no more than a hundredth of the byte limit, about 328 KiB, is never over it.
  - **128 places in all, from 32.** A place costs little until data arrives, since the 32 MiB byte limit still bounds memory. Keeping every link out now takes 128 links with a transfer each, or 100 holding a hundredth of the bytes each. The sending limit stays 32 (spec §12), as `TRANSFERS_SENDING_MAX`.
  - **An empty start makes no room.** A start stating 0 bytes is whole at once and frees its place again, so it never drops another's transfer: one whose hash doesn't check is refused, and one that does is taken only if a place is free.
  - **No minimum rate, unlike ADR 0020's option 1c.** Review showed two faults. A receiver knows only its own interface, so a necessary transfer from a LoRa node that crossed a relay onto TCP would have been judged by the fast rule and cut off after about 30 KB. And it raised an attacker's cost little: a link that stalls can start again at once. The D26 stall and time limits stand unchanged.
  - **A reserve in the inbound budget (`kouneli-node`, D59).** Claims share the budget less a tenth, and the tenth serves each flow's first two packets in a second. A flow with a claim takes from capacity past it only while the claims not yet used and the reserve still fit. So a packet from a flow that was quiet gets through beside a busy one. One flow alone now gets 90 packets a second, not 100.
  - **Two window places for messages (D137).** A transfer has at most 6 of its link's 8 messages awaiting acknowledgement. Messages to the same destination then go on the link, in their class, and are sent again if lost.
- **What it doesn't do:**
  - **Stop a stranger with many links.** Each link is a share. Keeping out a transfer within a hundredth of the byte limit takes 100 links or more, each holding a transfer, but they need to send almost nothing: a start, then a chunk within each two-minute stall, or a fresh start. The link table bounds them at 768 links started by peers (D25). Reserved room for peers an application names needs links that prove who started them, and a §12 change (ADR 0020, option 1d).
  - **Protect larger transfers as well.** A transfer above the floor can be over its share as soon as more links hold transfers, and a link that holds nothing can then drop it with one start: four 8 MiB transfers fill the room, and a fifth link's start drops one. Ithrane's pieces of 256 KiB are under the floor.
  - **Tell a dropped sender only once in every case.** A link remembers only its last refused ID, so if one start drops two of a link's transfers, chunks still arriving for the first earn a second refusal. Kouneli senders have one transfer per link.
  - **Spare a transfer's sequence numbers.** Messages beside a transfer now take link numbers while it runs, so a transfer that started with barely enough can run its link out and end `Unconfirmed` (D137).
  - **Keep the reserve from junk.** Single packets with made-up link IDs can take it, as they can take the anonymous flow (D59).
  - **Make transfers faster.** ADR 0020's part 2 does that. A transfer loses a quarter of its window for now, and a lone flow a tenth of the budget.
- **Revisit when:** ADR 0020's part 2 scales budgets and windows with the interface, or field data shows honest transfers dropped by fair shares.

### D147. Faster transfers on fast interfaces (ADR 0020, part 2)

- **Why:** One 1 MiB transfer between two nodes over TCP went at 34 KiB/s on loopback and 22 KiB/s at a 100 ms round trip, measured on main at ef46535 by `kouneli-runner`'s `transfer_speed` test. Ithrane fetches a cut-off zone's blocks as transfers of up to 256 KiB (its D-56). Three limits set those speeds: the inbound budget of 100 packets a second (D30), the proofs budget of 100 checks a second that each acknowledgement spends (D62, D63), and the window of 8 messages (D24).
- **Choice:** interfaces of 1 Mbit/s or more (`LOW_BANDWIDTH_BPS`) change. Slower ones keep what they had.
  - **Budgets scale with the interface, under a node budget (`kouneli-node`, D30, D59).** A fast interface may deliver 1,000 packets a second for opening, not 100. The fast interfaces together may deliver 4,000, shared between them by the same claims as an interface's flows. An interface is checked first and then the node, and a packet the node refuses is given back to its interface. Slow interfaces aren't counted against the node budget, so busy TCP connections can't squeeze a radio. Before this, nothing bounded the total: a stranger with many connections cost 100 a second for each.
  - **The node's own sends pay for their acknowledgements (`kouneli-link`, `kouneli-node`, D63).** The first transmission of a message this node sends, on a link it opened over a fast interface, covers one signature check of an acknowledgement naming it (`CHECKS_PER_TRANSMISSION`). A covered check spends no budget. So a transfer's acknowledgements cost the node no more checks than it would make for the real ones. Retries aren't covered, since a peer can force them by not answering, and nor are a responder's messages, since they answer what the peer sent. Every other check spends the own-link budgets as before, unchanged.
  - **A wider window, agreed per link (`kouneli-link`, `kouneli-transfer`, `kouneli-node`, D24, D26).**
    - A new transfer frame, 0x06 *window*, carries a 2-byte span.
    - While a node holds a transfer arriving on a link over a fast interface, it takes messages up to 64 ahead on that link, and tells the sender with a window frame. It widens only once the frame is sent; if its own window is full, it tries again with the transfer's next frame.
    - Once it holds none, it takes 8 again, with no frame: a sender goes back to 8 when it hears its transfer received or refused, by that transfer's ID. *Changed by D148: or when it gives the transfer up.*
    - It doesn't widen while the bound on messages far ahead, below, is reached.
    - A sender on a fast interface sends up to what the peer allows, or its congestion window if that is less. The congestion window starts at 8, grows by one for each acknowledgement, and halves when a retry goes out, never below 8. A transfer still leaves two of the window's places for messages (D146).
    - A peer that sends no window frame, such as an older Kouneli, keeps 8.
  - **Late duplicates.** A message up to the widest span the receiver has granted behind the next expected one is proved again, so narrowing the span never stops answering the sender's late retries.
  - **A bound on messages far ahead (`kouneli-link`, `kouneli-node`).** A link table takes a message more than 8 ahead only while it holds fewer than 8,192 messages waiting for an earlier one over every link (`EARLY_AHEAD_MAX`), about 3.3 MiB. A message refused for it gets no proof, so its sender retries. A message already waiting is a duplicate whatever the span, and is proved again. Messages waiting past a narrowed span, or behind a gap a peer never fills, count until they're delivered or the link closes. *Changed by D148: closing the link when its transfer stalled was wrong; a link now closes for how long its gap has lasted.*
- **Measured** on the same test, release build, on an Apple-silicon Mac; "after" is three runs, the lowest while other builds loaded the machine:

  | Transfer | Loopback | 100 ms round trip |
  | --- | --- | --- |
  | 1 MiB, before | 34 KiB/s | 22 KiB/s |
  | 1 MiB, after | 471–475 KiB/s | 199–204 KiB/s |
  | 4 MiB, after | 336–384 KiB/s | 211–212 KiB/s |

  The 4 MiB figure is the sustained one. A lone flow is served about 900 packets a second, and each chunk's acknowledgement spends one on the sender, so a transfer runs near 900 chunks a second, about 355 KiB/s of payload; runs measured up to a little above that, which budget seconds counted by the clock rather than from the transfer's start allow. A 1 MiB transfer finishes within three or four budget seconds, the first barely claimed, so it measures faster. ADR 0020 estimated about 400 and 250.
- **Unlike ADR 0020's option 3b.** The ADR proposed a cap of two checks per transmission, with the own-link budgets raised to 1,000 a second per fast interface and 4,000 per node. Building it showed a fault in the cap: two forged acknowledgements of each transmission would leave the real one unchecked, so an attacker on the path could make every message retry until its link failed. Covered checks give what the cap was for, forgeries that cost no more than the node chose to send, and the real acknowledgement is still checked from the budget. The own-link budgets stay at 100 per interface and 400 per node.
- **What it doesn't do:**
  - **Bound CPU on a small board.** A stranger can force roughly 4,000 decryptions a second over the fast interfaces, and the checks the own-link and proofs budgets allow. On top of those, the node checks one acknowledgement per message it sends on links it opened, up to about 900 a second per fast interface, and a peer the node is sending to, such as one that asked an application for blocks, chooses how fast that is. All told that is a sizeable share of a desktop core and several times that on a Pi; it hasn't been measured.
  - **Count slow interfaces against the node budget.** An interface under 1 Mbit/s keeps its own 100 a second outside it. A stranger who can open many slow connections, such as Bluetooth ones at 100 kbit/s, is bounded only by how many the node accepts.
  - **Share the bound on messages far ahead.** A stranger with about 133 links can fill it, for as long as D148 says. Meanwhile new transfers keep the window of 8, and wide ones already running retry what lands too far ahead.
  - **See past its own interface.** A node judges a link fast by the interface it uses, as D146 found for transfers. Two TCP nodes whose link crosses a relay onto a LoRa hop agree on 64; the relay's queue and the halving after retries are all that slow them.
  - **Narrow a sender's window early.** A peer may allow 64 on a link this node opened without holding a transfer. The node then keeps up to 64 of its own messages outstanding there, about 32 KiB, when its own application sends that much: up to about 32 MiB over a full table of 1,024 links.
  - **Use bigger messages or cheaper acknowledgements.** ADR 0020's options 3d and 3e are left for later; they would lift the cap of about 900 chunks a second.
  - **Make the new numbers final.** The node budget, the window of 64 and the 8,192 bound are *provisional* until measured on hardware.
- **Revisit when:** measured on a Pi, or field data shows honest transfers held back by the node budget, the window or the bound on messages far ahead.

### D148. Gaps, retries and windows that disagree (corrects D147)

- **Why:** D147 was merged before a review of its last changes. That review found four faults, each reproduced by a test:
  - **Healthy links closed.** A link closed if any message waited behind a gap when a transfer on it timed out, even a gap a moment old, and on slow interfaces too. Messages already acknowledged were lost.
  - **The shared bound could be held for good.** That close ran only when a transfer timed out. A stranger who aborted or finished its transfers left 8,192 messages waiting on 133 links for as long as it kept them alive.
  - **Links failed when the windows disagreed.** A sender at 64 facing a receiver taking 8 spent its five tries on messages the receiver had to refuse.
  - **The sender stayed at 64** after giving up a transfer whose answer came late or never.
- **Choice:**
  - **A gap has a time limit (`kouneli-link`).** A link that holds 8 messages or more behind the same gap for twelve minutes (`GAP_MAX_US`, *provisional*) closes, with a close packet, as timed out. That is as long as a link may go without hearing anything new (D25). The time runs from when the gap was first seen, and starts afresh when messages are delivered. An honest sender fills a gap or fails the link within five minutes of the gap's message coming within reach of a retry, below. That message can wait behind earlier ones whose acknowledgements were lost: cases built for the review, with round trips of 2 to 24 seconds, took up to ten minutes, and six minutes closed them. Transfers play no part, so it doesn't matter how one ends. A link that never widened holds at most 7, so slow interfaces keep what they had.
  - **Retries stay within any receiver's reach (`kouneli-link`, D24).** Only messages within 8 of the oldest unacknowledged one are sent again. One further on spends no more tries, and is due as soon as acknowledgements bring it within reach. Its first transmission still counts, so it has four left.
  - **Giving a transfer up narrows the sender (`kouneli-node`).** It goes back to 8 when its transfer times out with no other to the same destination waiting. If one is waiting, that one's answer does it.
- **Measured** in a simulation of two link tables: 50 ms each way, a message a millisecond, 2,600 messages (about 1 MiB), 100 runs each, losing only the sender's packets.

  | Sender, receiver | Loss | Links failed before | Links failed after | Mean time before | Mean time after |
  | --- | --- | --- | --- | --- | --- |
  | 64, 8 | 1% | 18 | 0 | 28.3 s | 31.1 s |
  | 64, 8 | 2% | 65 | 0 | 66.6 s | 53.2 s |
  | 64, 8 | 5% | 100 | 0 | none finished | 108.3 s |
  | 64, 64 | 1% | 0 | 0 | 13.6 s | 14.0 s |
  | 64, 64 | 5% | 0 | 0 | 33.5 s | 36.4 s |

  Holding back only from the second retry on was tried too: 9 of 100 links still failed at 64, 8 and 5%.

  A hundred runs hide rare failures. In 1,000 more runs of the new code, 11 links failed at 64, 8 and 5%, 2 at 64, 64 and 5%, and none at 64, 8 and 1% or 2%.

  Losing packets both ways is harder. The same transfer, 20 or 40 runs each, against the new code with only the retry limit off:

  | Sender, receiver | Loss each way | Links failed without the limit | Links failed with it |
  | --- | --- | --- | --- |
  | 64, 8 | 1% | 6 of 40 | 0 of 40 |
  | 64, 8 | 5% | 40 of 40 | 2 of 40 |
  | 64, 8 | 10% | 20 of 20 | 18 of 20 |
  | 64, 64 | 5% | 1 of 40 | 2 of 40 |
  | 64, 64 | 10% | 12 of 20 | 10 of 20 |

  Runs that finished at 64, 64 took 13% longer with the limit at 5%, and 21% longer at 10%.
- **What it doesn't do:**
  - **Keep strangers from the bound.** The time limit frees room that nobody tends, but a stranger who fills each gap in time and leaves another can hold it cheaply: with 256 links, and a gap in every second message, for under one message a second. New transfers then keep the window of 8, about their speed before D147. A transfer already wide faces a receiver taking 8, as in the tables above.
  - **Save every slow link.** A link whose acknowledgements are lost for many tries in a row, over a round trip of seconds, can still reach twelve minutes and lose messages it had acknowledged, as any link that fails can (D24).
  - **Tell a sender that has narrowed on its own to widen again.** If it starts another transfer in the moment before the receiver gives the last one up, the receiver is still wide and sends no new frame, so that transfer runs at 8.
- **Revisit when:** field data shows links closed for gaps an honest sender was still filling, or the bound held in practice.

### D149. The harness works with any agent, and without one

- **Why:** the repository is public, so changes can come from people and from other agents. The rules, recipes and CI already suited anyone, but two things lived only in Claude Code's hooks: which paths are protected, and what to check before stopping. The protected paths were also written out in four places that had drifted apart. `CODEOWNERS` lacked the Android build's files, `kouneli-delivery` and `kouneli-mode`. Neither it nor the guide's merge table named `kouneli-node`, `kouneli-transfer`, `kouneli-vectors`, `kouneli-wasm` or `kouneli-js`.
- **Choice:**
  - **One list.** `xtask/protected-paths.txt` names the protected paths. The guard hooks read it, and block everything if they can't. The agent guide points to it.
  - **A check.** `cargo xtask check-owners` fails if that list and `CODEOWNERS` don't match, if a crate isn't in exactly one row of the guide's merge table, or if one that needs a human merge has no owner. It also keeps `CODEOWNERS` to plain paths with one set of owners, because GitHub uses the last line that matches a file.
  - **`tools/testing/` is protected too.** Its scripts decide which crates the test tiers cover. The shell hook doesn't look for it, or for the root `Cargo.toml`, because too many ordinary commands name them.
  - **Pull requests from outside are merged by a human,** whatever they change.
  - **`just done`** holds what the Stop hook decided. The hook only calls it.
  - **`.claude/` stays,** as a thin layer over these. No hooks are written for another agent until someone uses one here.
- **What it doesn't do:** stop an agent without hooks from editing a protected path. The check compares lists; it doesn't look at what a change edits. That takes branch protection with code owner review, below.
- **Revisit when:** a second agent is in regular use here, or there is a second maintainer.

## Deferred past the MVP

| Item | Until | Note |
| --- | --- | --- |
| The radio on, real-radio measurements | Before Phase 3's field test | Moved from the Phase 1 gate by D69; the RNode driver is built with the radio off |
| RNode over Bluetooth | Before Phase 3's field test | A radio, so it moved with the radio by D69; needs Android's Bluetooth (Phase 2) first |
| Wi-Fi HaLow and long-range Wi-Fi measurements | Before Phase 3's field test | Moved from Phase 2 item 12 by D75; the links carry IP, so TCP and UDP already run over them |
| `kouneli-ffi` (UniFFI, WASM) | Phase 2 | |
| Keys encrypted at rest, OS keystores | Phase 2 | See D10 |
| Group delivery, store-and-forward | Phase 3 | Spec §16; decided in D76 and D77, built in Phase 3 items 9 and 10 |
| Interface access codes | Before any internet-exposed deployment | See D12 |
| Ratchets, or forward secrecy for single packets another way | After the MVP, when something needs it | ADR 0004 describes the reference's; Kouneli's needn't match (ADR 0019) |
| Persistent path tables | When restart convergence hurts | See D13 |
| Changing the wire format (native mode) | When something needs more than the format built from 1.6.0 can carry | Spec §4, ADR 0019; Kouneli's extensions travel in ordinary packets (D78) |
| Announcement spam control beyond rate limits | After Phase 1 field data | Spec §17 default |

## Left to the human

| Item | Recommendation |
| --- | --- |
| Branch protection (Phase 0 item 1) | Turn it on now that the repository is public (D149): require a pull request and the four PR checks, and block force pushes and deletion. Leave code owner review off while there is one maintainer, who can't approve their own pull requests. Until review is on, nothing stops a pull request from changing the checks it runs under, so look for protected paths before merging. |
| Private vulnerability reporting | Turn it on in the repository's security settings: `SECURITY.md` sends people there (D149). |
| Heartbeat (Phase 0 item 10) | Do it now: it takes about five minutes on healthchecks.io. Until it exists, every nightly run fails at its pings. |
| Reticulum license review | Still owed: the human chose to publish `v0.1.0-alpha.1` without it (D143). Due before the next release. `docs/provenance.md` lists what to review: every part for which the reference's source was read. The human also confirms that the list is complete. |
| Radio regulations (§7 *verify*) | Before any real transmission (Phase 1 item 15). |
