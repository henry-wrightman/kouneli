# ADR 0011: Group delivery

Status: accepted (2026-11-21, the human), Phase 3 item 1. It takes effect with the human's spec §11 and §12 patch, a protected change shared with Ithrane (D76).

## Context

**What the spec asks.**
- §11: "efficient delivery to a fixed, signed membership list, such as an Ithrane zone's validators, without flooding the whole mesh". On LoRa, evaluate deterministic transmit slots per member.
- §12: `send_group(&GroupId, class, payload) -> Result<GroupReceipt, SendError>`. Nothing says how a group gets its members.
- D6: until Phase 3, `send_group` returns `SendError::Unsupported`.

**What Ithrane needs** (its spec §14, D-10, D-19):
- Committees have 4 to 21 validators.
- The committee gets proposals, TCs and forwarded transactions, up to 380 bytes each. Votes go only to the next leader.
- Each member's result is handled on its own, so one unreachable validator never blocks the others.
- Each node's peers file names every member's Kouneli identity and zone destination.
- Committees change in Ithrane's Phase 2.
- Ithrane has three `Network` implementations of its own: `kz-sim`'s, and two test doubles. They return the API's types, so they need to build them.

**What Kouneli has.**
- `GroupId`: 16 bytes.
- `GroupReceipt`: `Clone`, with one field, `members`.
- `send_group` in `kouneli-core`, which returns `Unsupported`.
- `SendError::PayloadTooLarge` already says that for a group send, `max` is the smallest limit among the members.
- `KouneliNetwork::send_group` in the bindings.
- `kouneli-core` was at 1,213 of its 1,500 lines, tests included. (This said 637, counting `src/` only. Stage 1 took it to about 1,690, and the human raised the budget to 2,500 on 2026-11-21.)

**What the pinned reference offers.** Read from its source (1.6.0), and not yet observed by the interop rig, its group destinations:
- are encrypted with a key that every member must already hold;
- are never announced and have no path, so relays never forward them; a group packet that arrives having been forwarded is dropped as a protocol violation;
- have an address that is the hash of an application name, not of a member list.

So without Kouneli-only extensions, one transmission reaches only the members that hear the sender directly, on a medium they share, and only those that hold the key.

**What it costs on LoRa.** Estimated with the LoRa time-on-air formula at SF10, 125 kHz, CR 4/5, an 8-symbol preamble and CRC on; not measured. The formula gives 1.19 s for a 120-byte frame, where Kagai et al. measured 1.3 s (Ithrane ADR 0005). An SX127x frame carries at most 255 bytes, so a packet above that takes two frames.

How big a 380-byte proposal is on the air:
- **In an encrypted single packet, to one member:** 483 bytes (header 19, ephemeral key 32, IV 16, 384 of padded ciphertext, MAC 32). Two frames, about 4.35 s.
- **Encrypted with a key the members share:** 451 bytes, with no ephemeral key. Two frames, about 4.10 s.

At the 1% duty cycle most EU 868 MHz sub-bands allow (§7), a node may transmit for 36 s an hour:

| Committee | Copies, one per member | Time on air | Proposals an hour | With one transmission |
| --- | --- | --- | --- | --- |
| 4 | 3 | 13 s | 2 | 1 copy, 4.1 s, 8 an hour |
| 7 | 6 | 26 s | 1 | 8 an hour |
| 21 | 20 | 87 s | one every 2.4 h | 8 an hour |

On LoRa at 1%, one copy per member can't carry a committee's traffic. Even one transmission a message allows only a handful an hour. A LoRa zone may need the 10% sub-band (869.4–869.65 MHz), US rules, a faster setting, or smaller messages, and that is the field test's question (Phase 3 items 7 and 16). Over TCP and UDP, where Ithrane runs today, one copy per member costs little (D6).

## Options

- **A. One copy per member, behind `send_group`.**
  - `kouneli-core` sends one `send` to each member and keeps each result.
  - It works over every interface and every number of hops, against the reference too, because each copy is an ordinary single packet.
  - Costs N−1 transmissions.
- **B. One transmission to the members who hear the sender directly.**
  - The packet is encrypted with a key the group shares, as the reference's group destinations are, on interfaces where members are direct neighbours on a shared medium (LoRa, UDP broadcast). The rest get option A's copies.
  - On LoRa it saves a transmission for every neighbour after the first.
  - It needs the key handed to each member and replaced when membership changes, which no part of Kouneli does yet.
  - It needs an on-air address. The reference's is a name hash, not a `GroupId`.
  - It needs to know which members are one hop away. The path table knows hops, but on a shared medium not whether everyone hears everyone.
  - Proofs: a member that takes a group packet has no single-packet proof to send. Kouneli could prove it with its own identity, which would be Kouneli-only behaviour (item 3).
- **C. Relays forward one copy per hop toward members.** An Kouneli-mode extension: a signed membership list travels with the packet or ahead of it, and relays forward toward the members they have paths to. This is the only option that saves airtime across hops. It needs item 3's negotiation and the most new wire format.

Deterministic transmit slots (§11) are about when each member transmits, not how a message reaches all of them. They fit with B and C alike, and need the simulator's collisions first (Phase 3 item 11).

## Decision

1. **The API, once, for every stage.**
   - **Defining a group:** `define_group(&self, members: &[Destination]) -> Result<GroupId, GroupError>`.
     - Members are destinations, because sends go to destinations: Ithrane's zone destination for each member.
     - The id is `group_id(members)`, a public function in `kouneli-core`, so Ithrane's simulator derives the same id. It is the first 16 bytes of SHA-256 over the ASCII bytes `ami.group`, then each distinct member's 16-byte destination in ascending byte order.
     - A changed list is a new group: §11's "fixed" list. Defining the same list again returns the same id.
     - At most 64 members a group, counting duplicates once, and 16 groups a node; Ithrane needs 21, and one or two at a time. `GroupError` names the bound that was hit, an empty list, or a closed node.
   - **Forgetting:** `forget_group(&self, group: &GroupId)` removes the group for every caller on the node, since an id is shared by everyone who defines the same list. Forgetting an unknown id does nothing, and receipts already returned stay valid.
   - **Sending:** `send_group` fails as a whole only when:
     - the node is closed (`Closed`);
     - the group isn't defined here (a new `SendError::UnknownGroup`; `SendError` is `#[non_exhaustive]`);
     - the payload is above the smallest `max_payload` among the members it will send to (`PayloadTooLarge`).

     Otherwise every member is tried. Each member's own result is a `SendReceipt`, or the `SendError` that member's send met: `NoPath`, `QueueFull`, `RateLimited`, `NotPermitted`, `PayloadTooLarge`, or `Closed` if the node closed partway through.
   - **The node's own destinations,** checked at send time against those registered, are left out of that send: they count toward the 64, but not toward the `max_payload` minimum, and have no entry in the receipt. A group of only the node's own destinations gives an empty receipt.
   - **Order:** members are tried in an order that starts one place later on each send, so when a class's queue fills, the members that get `QueueFull` change from send to send.
   - **`GroupReceipt`:**
     - stays `Clone`;
     - lists each member it tried with its result;
     - `delivery()` returns counts now: delivered, unconfirmed, pending, and not sent;
     - `delivered()` waits until none is pending; with no members it returns at once.

     A public constructor from the per-member results lets other `Network` implementations build one, as `SendReceipt::accepted` and `tracked` do.
2. **Stage 1 is option A** (Phase 3 item 9), in `kouneli-core` over `Backend::send`, so the reference backend and the simulator get it alike. No wire change. Ithrane moves committee traffic to `send_group` and keeps its per-member handling.
3. **Stage 2 is option B on LoRa,** before the field test. It waits for:
   - item 3 (Kouneli mode), for the key exchange, the on-air address and the proofs;
   - item 11 (collisions in the simulator), to measure B against A;
   - an interop observation of the reference's group destinations.

   It needs its own ADR. "Signed" in §11 lands there, because that is when a membership list first leaves the node: the list is signed by the node that defined it, and members accept it only from identities their application names.
4. **Option C only if the field test shows zones spanning hops on LoRa.** Until then, a member beyond one hop gets option A's copy.

## Consequences

- **A §11 and §12 patch:**
  - `define_group`, `forget_group` and `group_id`;
  - `GroupError` and `SendError::UnknownGroup`;
  - `GroupReceipt`'s per-member results and `GroupDelivery`;
  - the rules above, in place of D6's;
  - a sentence in §11 that groups are delivered one copy per member until stage 2.
- **Ithrane, when it re-pins:**
  - its three `Network` implementations add `define_group` and `forget_group`;
  - `kz-sim` uses `group_id` and builds receipts with the constructor;
  - `kz-net` defines its committee as a group and reads each member's result from the receipt instead of from separate sends.
- **The bindings:** `KouneliNetwork` gains `defineGroup` and `forgetGroup`. `sendGroup` returns an `KouneliGroupReceipt` object: `members()` as a list of records (destination, receipt or error), since iterators and borrowed results don't cross UniFFI, and `delivery()` and `delivered()` as counts. Built with typed `TooManyMembers` and `TooManyGroups` errors carrying their bound.
- **A new invariant, proposed as GROUP-1:** a group send tries every member except the node's own, and no member's failure stops the others. The human adds it to `spec/invariants.toml` with stage 1's tests.
- **API vectors** for groups in `spec/vectors/` (API-2), shared with Ithrane, including `group_id` on fixed lists.
- **D6 is superseded** once the patch lands. `GroupId`'s doc comment, which says `send_group` returns `Unsupported`, changes with stage 1.

## Not verified

- **The reference's group destinations.** Read from its source, not yet observed. The interop rig observes them before stage 2 relies on them.
- **The airtime figures.** Estimated from the time-on-air formula and Kouneli's packet overhead, checked against one measured figure from Kagai et al., not from Kouneli on a radio. Phase 3 item 16 measures them.
- **Whether Ithrane's LoRa zones fit within one hop,** which decides whether stage 3 is needed.
