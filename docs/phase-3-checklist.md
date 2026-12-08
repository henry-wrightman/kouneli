# Phase 3 checklist

**Status: draft (2026-11-20).** Phase 2 is still open: its gate waits on Bluetooth LE between two phones (Phase 2 item 11). This list was drafted early so the decisions can start; work items wait for their decisions, and for Phase 2's gate where the human says so.

Goal (spec §16): group delivery, store-and-forward, a browser gateway, serial and packet radio, and LoRa on real radios.

**Gate:** real-radio measurements published (§15); Ithrane zone traffic runs over Kouneli in a field test, including delivery to a node that was out of range. Every invariant names a passing test (`--require-tests` on).

**Order:** the decisions first (items 1–8), because each new delivery mode, the gateway and the packet-radio interface need a spec change, a dependency or a regulatory answer that only the human can give. Then the work items, which can run in parallel once their decision lands. Hardware runs (items 16–19) wait for the hardware; the field test (item 20) comes last, since it needs most of the rest.

## Decisions first (human, with an agent's proposal)

1. [x] **Group delivery: what it is** (§11, §12, D6). §12 has `send_group(&GroupId, …)` and a `GroupReceipt`, but no way to say who is in a group, and §11 says only "a fixed, signed membership list … without flooding the whole mesh". Questions for an ADR and a §12 patch, shared with Ithrane (its D-19):
   - **Membership.** How an application defines a group: a signed list of member identities, its signer, how a node learns it, and how it changes (Ithrane committees change in its Phase 2). The `GroupId` is derived from what?
   - **Delivery.** Fan-out by the sender, one copy per member, on the same wire as `send`; or one transmission that every member on a shared medium hears (the reference's group destinations, with a shared key, or an Kouneli-mode packet), with relays forwarding only toward members.
   - **Receipts.** What `GroupReceipt` reports: members handed the message, members that proved it, or both.
   - **LoRa.** Whether deterministic transmit slots per member (§11, Kagai et al. 2026) are part of it, or wait for measurements.

   *Decided (D76, ADR 0011), taking effect with the human's §11 and §12 patch: groups defined by their members' destinations, each member's result in the receipt; one copy per member first, one transmission to members on a shared medium before the field test, relays forwarding only if zones span hops.*
2. [x] **Store-and-forward: what it is** (§1 goal 3, §10, §13). Messages held by relay nodes until the recipient appears, within size and time limits. Questions for an ADR and a §12 patch:
   - **Who holds.** Which nodes store for others (transport nodes, or ones configured to), and how a sender's node chooses one.
   - **How the recipient appears.** Its announce, a path request, or the recipient asking; and how a relay knows the message reached it.
   - **The API.** Whether `send` holds automatically when there's no path, or the application asks; and what the receipt says while the message waits (`Pending` for hours?).
   - **Limits** (§13): storage per destination and in total, expiry, and per-sender caps, so a relay can't be filled by one sender.
   - **Privacy.** Stored messages stay encrypted to the recipient, as single packets already are; what a relay learns from holding them.

   *Decided (D77, ADR 0012), taking effect with the human's §10, §12 and §13 patch: `send_with` and `SendOptions::hold`, held by the sender's node and sent again when the recipient appears, until its proof or the hold ends; custody at store nodes only if two ends that are never up together need it.*
3. [x] **Kouneli mode and its negotiation** (§4, §11). Group delivery and store-and-forward may each need something the reference doesn't carry. §11 says extensions are versioned and negotiated per peer, and a peer without them still interoperates. The decision register defers native mode "when Ithrane needs something compatibility mode can't carry". Decide whether items 1 and 2 need it, and if so how a peer learns another speaks Kouneli mode (announce app data, a link-level exchange, or a separate destination).

   *Decided (D78, ADR 0013), taking effect with the human's §8 and §11 patch: Kouneli mode is messages between Kouneli nodes in ordinary packets, to each node's `ami.node` destination, announced every 6 hours and freshly on a path request; peers learn of it from 7 bytes at the start of the app data of every announce. No native mode.*
4. [x] **The browser gateway: an ADR** (§7, §14). Browsers can't open raw sockets, so they reach Kouneli through a WebSocket gateway. Questions:
   - Does the browser run Kouneli's core in WASM (`kouneli-ffi`'s WASM bindings, §3) with a WebSocket interface, or is it a thin client of a gateway node that holds the identity?
   - Where the gateway runs (`kounelid` on zone boxes, Ithrane §15), what it accepts, and the access codes D12 asks for before any internet-exposed deployment.
   - TLS, origin checks and per-connection limits (§13).

   *Decided (D79, ADR 0014), taking effect with the human's §7 and §14 patch: a browser runs an Kouneli node (`kouneli-wasm`) and connects over a WebSocket to a gateway node (`kouneli-ws`, in `kounelid`), one packet per message; TLS in front of it, origins checked, connections capped with shared budgets, browsers' announces relayed onto IP interfaces but not radio ones.*
5. [x] **Serial and packet radio (KISS): scope** (§7). Which gear: KISS TNCs over serial, and on what bands. Amateur bands forbid encryption, so this meets the amateur policy (D53, D68) head on: what Kouneli may carry there, if anything beyond announces and plain messages.

   *Decided (D80, ADR 0015), taking effect with the human's §3 and §7 patch: a KISS interface in `kouneli-iface` over serial or a software TNC's TCP port, licence-free gear first, the RNode's gate, port and channel made radio-neutral first, airtime from the bit rate; amateur only with a callsign and identification, and refused at `kounelid` until then; `kouneli-iface`'s budget to 8,000.*
6. [x] **Dependency approvals,** each pinned to a major version with a reason, in the PR that first needs it: a WebSocket library, the WASM toolchain and its bindings (`wasm-bindgen` or UniFFI's WASM support), and anything items 1–5 choose. `check-arch` places each (D69). *Decided (D81), taking effect with the human's patch: no WebSocket library (`kouneli-ws` writes its own server side), `sha1` in `kouneli-crypto`, the `wasm-bindgen` family in `kouneli-wasm` for `wasm32` only, and `getrandom`'s `js` feature in `kouneli-crypto`.*
7. [ ] **The field test plan** (§16), with Ithrane: where, how many nodes and which links (RNodes, Pis, phones; HaLow if it's at hand, D75), the region and frequencies, and what counts as "delivery to a node that was out of range": how long out of range, and over which links it comes back.
8. [ ] **Radio regulations, before anything transmits** (D53, D68, D69, §7 *verify*): the amateur policy, §7's EU 868.0–868.6 MHz value, and a US narrow channel. The human's, since agents never transmit (agent guide, rule 7).

## Work (agent unless marked; one concern per PR)

9. [x] **Group membership and `send_group`** (items 1, 3). The membership type and its verification, `send_group` over it, `GroupReceipt` as decided, the API vectors (API-2) for it in `spec/vectors/`, and an invariant for what a group send guarantees. Simulator tests: a committee of 4 to 21 over Wi-Fi and LoRa link models, against one `send` per member. *Done with the simulator's committee tests (D85): over LoRa at 21 members, links and the 10 s proof wait dominate. Stage 2, one transmission to the members in range: ADR 0016, accepted (D87), built in two parts (D88 to D96), and on behind `NodeOptions::kouneli_mode`. Real radios wait for item 16.*
   *So far: stage 1 in `kouneli-core` (`define_group`, `forget_group`, `group_id`, one copy per member with each member's result in `GroupReceipt`), with GROUP-1 and `kouneli-core`'s budget at 2,500 (the human's). The bindings' group calls too: `defineGroup`, `forgetGroup`, and `sendGroup` returning `KouneliGroupReceipt` (`kouneli-ffi`'s budget at 1,500, the human's). The group API vectors' runners too, in Rust and Kotlin (`define_group`, `forget_group`, `send_group`), with the vectors themselves a patch for the human. The vectors landed in `1184071`.*
10. [ ] **Store-and-forward on relays** (items 2, 3). Holding, expiry and the §13 caps, delivery when the recipient appears, and the receipt. Simulator tests: a partition that heals after the sender gave up waiting, a relay full of one sender's messages, a recipient that never returns. Fuzz targets for any new packet or stored-record parser (§15).
   *So far: the API (D77): `SendOptions` with a hold of at most seven days, `send_with`, `SendError::HoldFull`, through `kouneli-core`, the runner and the bindings (`sendWith` with `hold_ms`). Stage 1, the sender's node holding (ADR 0012): the holding table in `kouneli-delivery`, wired into the engine, with simulator tests for a recipient that comes back over more hops, one that never comes back, a lost proof and one that never proves. Stage 2, custody at store nodes, waits until the field test or Ithrane needs delivery between two ends that are never up together; the relay-side tests above belong to it.*
11. [x] **Collisions and idle gaps in `kouneli-sim`** (deferred "before LoRa capacity planning relies on the simulator"). Group delivery's choice between fan-out and one transmission, and transmit slots, is LoRa capacity planning. *Done (D82): `Air`, a shared channel with collisions, carrier sense as a setting, and no waiting on frames queued elsewhere. Nodes on it wait for packet splitting.*
12. [x] **A KISS interface** (item 5). In `kouneli-iface`, beside the RNode driver: KISS framing over serial, bounded queues and counters, the region limits and airtime budget (RADIO-1), the amateur-band rules, and a fuzz target for the framing.
    *Done (D99 to D111): the RNode's gate, port and channel made radio-neutral; the KISS session, driver and `kiss` fuzz target; `kounelid --kiss` and `--kiss-tcp`; a callsign and identification on amateur for KISS and the RNode alike, and `kounelid` taking amateur radios again, with a stop that waits for the sign-off. KISS is held both ways until item 8 (D104), as the RNode's radio is off (D69).*
13. [ ] **The browser gateway** (items 4, 6). The WebSocket interface on the gateway side, and the browser side the ADR chooses, with the API vectors run through it where the platform allows.
    *So far: the rules both drivers apply are in `kouneli-node` (D112): emission times (D58), the next frame (`next_frame_where`) and how soon to look again while frames wait (`look_again_within`). `kouneli-ws` exists (D113), with the handshake: `read_upgrade` and `Origins`, and a fuzz target. Its frames too (D114): `read_frame` and `Frame::encode`, with a fuzz target. Its listener and connections (D115): `listen_ws`, `WsAcceptor`, `InterfaceKind::WebSocket`, the cap, pings and the idle close. The gateway in `kounelid` (D116): `--gateway`, `--gateway-origin` and `--gateway-connections`, over the runner's `Node::accept_from`. The shared budgets (D117): the gateway's connections share announce checks, proof checks and new paths, two peers' worth each. The announce rule (D135): browsers' announces aren't relayed onto radios, which the runner marks. Next: `kouneli-wasm`.*
14. [x] **Paths for nodes that move** (§8, D74, ADR 0012). A node's newer announce over more hops is kept but not used while its old path is live, so sends follow a dead path for up to the path's expiry, 7 days by default. Decide when a newer, longer path replaces a live one (the reference marks paths unresponsive when sends go unproven), keeping ROUTE-2, with an adversarial review. Phones moving between zone boxes meet this first. *Done (D83): a later announce replaces a live path whatever its hops, and copies over fewer hops then shorten it.*
15. [ ] **Ithrane re-pins** (Ithrane D-19). Once `send_group` lands, Ithrane moves committee traffic to it, so one LoRa transmission can replace N−1. Kouneli's part: a changelog of §12 changes and the pin to move to.
   *Kouneli's part done: `docs/api-changelog.md`, from Ithrane's pin `fcd8657` to `fc30185`, checked by building Ithrane against it. Left: Ithrane's own re-pin, in its repository.*

## Hardware (human runs it; agent writes the tooling)

16. [ ] **The radio on, and real-radio measurements** (D69, §15). At least three RNodes and two Raspberry Pis. Confirm ADR 0005's facts on a real device, turn the transmit gate on, and publish throughput and latency per LoRa setting, because Ithrane's design depends on them. Keeping airtime across restarts (D64, D67) is measured here.
17. [ ] **RNode over Bluetooth from a phone** (§7, D69). Needs Phase 2's Android Bluetooth.
18. [ ] **Wi-Fi HaLow and long-range Wi-Fi** (D75, Phase 2 item 12). Bitrate and round trip on a real link, delivery-proof times, each priority class's throughput under load, and whether UDP broadcast crosses the bridge; fixes follow, such as the bitrate the announce budget assumes (D21).
19. [ ] **The two relay behaviours ADR 0004 still lists to observe** (D69), if relay behaviour matters by then.
20. [ ] **The field test** (item 7). Ithrane zone traffic over Kouneli, including delivery to a node that was out of range, with the results published.

## Added since the draft

21. [ ] **Listeners open to the internet** (D12, D28, §13), a decision with an agent's proposal. Ithrane's public network (Ithrane is now Ithrane) needs listeners that strangers can't fill and known validators can still reach. *Decided (D118, ADR 0017):* count connections per IPv6 /64 and /48; a full listener evicts from its most crowded network group; room kept for listed peers; room in the interface table for the node's own interfaces; Reticulum-compatible interface access codes (a spec patch, after observing the reference); and `kounelid` flags for the limits.
   *So far: decision 1 (D119): listeners count an IPv6 peer by its /64 and hold at most 8 from one /48. Decision 4 (D120): `kounelid` refuses a configuration whose accepted connections could fill the interface table, and `--interfaces` sets its size. Decision 6's limits (D121): `--listen-connections`, `--listen-per-address` and `--listen-per-site`; its kept-slot flags come with decision 3. Decision 2 (D122): a full listener evicts the newest connection of its most crowded network group. Decision 3 (D128, D129): slots kept for a list of address blocks, whose connections are never evicted, with `--listen-peers` and `--listen-kept`. Decision 5, access codes: the reference's observed (D130) and described clean-room in ADR 0004, the codec built in `kouneli-wire` (D131), and TCP and UDP interfaces take one (D132); radios and the flags come next.*
22. [ ] **Application data in announces** (§11, §12), a decision with an agent's proposal, asked for by Ithrane for its peer discovery. *Decided (D123, ADR 0018):* `set_announce_data` for an aspect, before or after subscribing, up to 256 bytes after Kouneli mode's field; `announces`, a bounded stream of the new announces heard for an aspect; a change announced at once within the identity's pace, a burst of 5 then one a minute. *So far: decisions 1 and 2 (D124): `set_announce_data`, and the data after Kouneli mode's field; decision 3 (D125): `announces`, and the shared vectors for both; decision 4 (D126): a change announced at once within the pace; both methods in the bindings and `android/vectors` (D127).*

## Carried, not gating Phase 3

- **Phase 2's gate,** until Bluetooth LE between two phones runs (Phase 2 item 11).
- **Before a public release:** the licence review (Phase 1 item 2), and Kouneli's own licence (spec §17).
- **Before any internet-exposed deployment:** interface access codes (D12), proposed with the other listener limits in item 21. The gateway (item 13) may be the first deployment; access codes don't suit it, and it waits for its shared budgets and the announce rule instead (D116).
- **Producing stamps** before the reference pin moves to `rns` 1.6.2, which drops traffic without them (ADR 0004; a §13 change).
- **Deferred, unchanged:** transfers over links (D32), persistent path tables (D13), announcement spam control beyond rate limits (spec §17, after field data), ratchets unless interop needs them.

## Decided

- **The public API changes only by protected change.** Items 1 and 2 each need a §12 patch, shared with Ithrane; nothing in Phase 3 changes §12 without one.
- **The radio stays off until item 8 is answered** (D69, agent guide rule 7).
