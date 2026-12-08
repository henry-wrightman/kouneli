# ADR 0016: Group delivery's stage 2, one transmission to the members in range

Status: accepted (2026-11-22, the human). ADR 0011's decision 3 left stage 2 for its own ADR. It takes effect with a spec §11 and §12 patch, a protected change shared with Ithrane (D87). §12's signatures don't change; its rule text does. The invariants come with the parts that test them, and the exact wire layouts with part 1.

## Context

**What ADR 0011 left.** Stage 1 sends one encrypted single packet to each member (D76). Stage 2 is option B on LoRa: one transmission, encrypted with a key the members share, to the members that hear the sender directly, with option A's copies for the rest. It waited for three things:
- **Kouneli mode (item 3):** done, ADR 0013. It gives peers' capabilities from announce app data, and `ami.node` for messages between Kouneli nodes.
- **Collisions in the simulator (item 11):** done, D82 and D85.
- **An observation of the reference's group destinations by the interop rig:** not done. See *Not verified*.

**What Ithrane sends to a committee** (ADR 0011): proposals, TCs and forwarded transactions, up to 380 bytes each, to 4 to 21 validators. Votes go only to the next leader, as single packets, so stage 2 is for the leader's messages to the committee.

**What Ithrane does today.**
- Every node defines the committee itself, from its own peers file, so every member computes the same `GroupId` (ADR 0011).
- It turns delivery proofs off for single packets (`kz-net`, `prove_deliveries(false)`).
- Its messages carry their signers, so a copy that arrives twice is harmless to it.

**What the reference does** (from its source, 1.6.0, ADR 0011; not observed): a group destination's packets are encrypted with a key every member already holds, are never announced and never forwarded (a forwarded one is dropped), and have no proofs. A reference node that isn't a member ignores them.

**What the simulator measured.** Radio-level, on one shared channel with every node in range of every other: `kouneli-sim/tests/group_stage2.rs`, the ignored `measurements_for_the_adr`.
- **Frame sizes are decision 3's:** a 483-byte single packet per member in stage 1, a 467-byte group packet in stage 2, and an 84-byte proof back from each member.
- **The radio model:** RNode's split-packet airtime, a 50 ms turnaround, and listening first with up to 64 backoff slots of 25 ms (D82, D85).
- *Simulated, provisional* until item 16 measures real radios.

| Setting, members | Copies, one each | One packet, proofs at once | One packet, proofs spread | One packet, proofs in slots |
| --- | --- | --- | --- | --- |
| SF7, 3 | 2.31 s; none missed; 4.1 s | 0.75 s; all 3 missed | 0.75 s; none missed; 2.6 s | 0.75 s; none missed; 1.5 s |
| SF7, 20 | 15.4 s; 6 missed; 20.4 s | 0.75 s; all 20 missed | 0.75 s; 2 missed; 8.3 s | 0.75 s; none missed; 5.3 s |
| SF10, 6 | 26.6 s; none missed; 33.4 s | 4.31 s; all 6 missed | 4.31 s; none missed; 13.9 s | 4.31 s; none missed; 10.2 s |
| SF10, 20 | 88.6 s; 5 missed; 105 s | 4.31 s; all 20 missed | 4.31 s; none missed; 32.3 s | 4.31 s; none missed; 23.8 s |

Each cell is the sender's airtime, the proofs it missed, and when it heard the last one. A stage-2 proof counts as missed if it never came or came after the deadline in decision 5.

The reply schemes, all listening first:
- **At once:** each member replies as soon as the packet ends.
- **Spread:** each member first waits a random delay within a window of 1.5 *reply slots* per member. A reply slot is a proof's airtime plus the 50 ms turnaround and a 20 ms guard: 224 ms at SF7, 973 ms at SF10.
- **In slots:** each member replies at its own slot.

What the numbers show:
- **One transmission costs the sender as much as one copy,** whatever the committee's size. ADR 0011 estimated 87 s for twenty copies at SF10; the simulator gives 88.6 s.
- **Answering at once misses every proof.** Members hear the packet at the same instant, and their turnarounds end together. The simulator is at its most pessimistic here: its carrier sense can't hear a frame starting at the same instant (D85), and real radios jitter. But answers need spacing.
- **Slots missed nothing,** on ten seeds with 20 members at both settings, and finished first.
- **Spread missed a few,** on 4 of 10 seeds at SF7 (up to 2 proofs) and on 5 of 10 at SF10 (up to 3), even with its window widened to 1.5 slots a member. Each missed proof costs a fallback copy (decision 4), 4.4 s at SF10.

**The airtime budget at 1%** (36 s an hour), for a leader at SF10:
- **Its fixed costs come first:**
  - its announces, about 9.4 s an hour per destination announced every 10 minutes (ADR 0013);
  - `ami.node`'s announce, about 0.3 s an hour;
  - key handling, about 4.3 s an hour spread out (decision 1);
  - its own proofs of other members' sends.
- **That leaves about 5 proposals an hour** with one transmission, against none with copies (one every 2.5 hours, before any fixed cost).
- **At SF7**, about 40 an hour against about 2.

## Decision

### 1. Keys: one per sender

Each node that sends to a group makes its own key for it: 64 bytes, as a §9 token needs. It gives that key to each other member that offers the capability (decision 8) and has a direct path on a LoRa interface, since only those can be expected (decision 4). A member uses the keys it was given only to open that sender's group packets.

The alternatives:
- **One key per group, from the node that defined it.** That needs a single definer, but in Ithrane every member defines the group, so it would mean many keys or an election.
- **A key derived without any exchange.** That needs group key agreement, which is far beyond stage 2.

**How keys move.** The sender gives each member its key in a *key message* to that member's `ami.node`. The member answers with a *key-accepted* message, signed by the member over the `GroupId` and the key's id. Both go whatever `prove_deliveries` says.
- **Acceptance is what makes a member *expected*** (decision 4). A transport proof would show only that the packet arrived, not that the key was taken. A member that hasn't defined the group, or that rejects the key, sends no acceptance.
- **Retrying:** a key message with no acceptance after an hour is sent again, hourly, for up to a day.
- **The sender keeps each expected member's identity** with its acceptance, to check that member's proofs, so it doesn't depend on the bounded table of known identities.

**The cost, estimated at SF10 with 21 members:**
- a key message is a single packet of about 355 bytes, two frames, about 3.4 s on air;
- a key-accepted message is about 195 bytes, one frame, about 1.8 s;
- one rotation costs the sender about 67 s, and each member about 1.8 s for its acceptance.

In Ithrane every member sends to the committee, so each node both rotates its own key and accepts 20 others: about 4.3 s an hour spread over a day.
- **Normally,** both kinds of message go in `bulk`, and a rotation spreads over hours.
- **After a restart,** they go in `sync`, so the node is back on one transmission sooner.

**Rotation.** A sender makes a new key:
- when the group changes (a changed list is a new `GroupId`);
- when it restarts (keys are kept in memory only, so nothing new goes to disk);
- on a timer, daily by default.

**Switching keys.**
- **On a timer rotation,** the sender keeps sending under its previous key, which members keep, until each member it expects has accepted the new one, or for a day at most. Members that haven't accepted by then stop being expected.
- **At the next rotation,** the previous key is dropped whatever happened, so a member holds at most two keys per sender.
- **After a change or a restart,** there's no previous key, so members get stage-1 copies until they accept the new one.

**A missed proof.** An expected member that misses a group packet's deadline (decision 5) is sent the key again, at most once an hour. It stops being expected until it accepts again.

### 2. Trust: anchored in each member's own definition

§11 calls for a "fixed, signed membership list". ADR 0011 expected the definer to sign it, with members accepting it from identities their application names. That would need a §12 change, to name those identities, and a list that leaves the node.

Instead, a member accepts a key message only if all of these hold:
- **Its own application has defined that `GroupId`.**
- **The signer owns one of that group's member destinations.** The key message carries the sender's public key and the name hash of its member destination, so the member recomputes the destination (§5) without depending on its bounded table of known identities.
- **The signature checks out.** It covers:
  - the `GroupId`;
  - the key's id and the hash of the key;
  - the recipient's identity hash, so a key message can't be moved from one member to another;
  - the sender's emission counter, which already increases across restarts (§8, ADR 0013) and serves as the sequence.
- **It isn't stale:** its counter is later than any accepted from that sender for that group. A key message more than two rotation periods older than the newest announce heard from the sender is refused. Within that bound, a member that restarted can be handed an older key; its missed proofs then trigger a resend (decision 1).

The key travels encrypted to the member, as any single packet does. No list ever leaves a node, so nothing needs signing beyond the key messages, and §12's signatures don't change. §11's "signed" no longer fits, and the patch replaces it (Consequences).

### 3. The group packet

- **Laid out as the reference lays out a group packet:** destination type *group*, never forwarded.
- **Destination:** the `GroupId`'s 16 bytes.
- **Payload:** a §9 token encrypted with the sender's key. Inside, in order:
  - an 8-byte counter, per key;
  - an 8-byte map of the expected members (decision 4), by rank;
  - a 2-byte reply slot length, in milliseconds (decision 5);
  - the class byte;
  - the message.
- **No key id is in the clear.** A member tries the keys it holds for that group: at most two per other member (current and previous), so at most 126 MAC checks for a 64-member group, counted against the arrival interface's inbound budget. A stable key id in the clear would label a sender's packets for a day.
- **Size:** 467 bytes for a 380-byte message (a 19-byte header, 16-byte IV, 400 bytes of padded ciphertext and a 32-byte MAC). That's two LoRa frames.
- **Replay:** a member keeps a window of the last 64 counters per key, as well as §8's duplicate cache, and drops a packet whose counter it has seen or that falls below the window. A recorded packet replayed after the cache has moved on is still refused.
- **Delivery:** only an expected member delivers it, with its bit set in the map. A member that isn't expected drops it, since a stage-1 copy is coming. An expected member delivers it once per message, to the stream of each of the group's member destinations that it owns: the stream a stage-1 copy to that destination would reach.
- **Who sent it is unknown to the recipient,** as with single packets (`from` is `None`). Any member holding a sender's key could forge a packet under it: the packet authenticates the group, not the sender. Ithrane's own messages carry their signers. Decision 5 bounds what a forger can make others spend.

### 4. Who the one transmission covers

A group packet goes only on LoRa interfaces that allow encryption: never on an amateur or plain interface (CRYPTO-1), and not on UDP broadcast, where reply timing isn't defined yet. It goes on an interface only when at least two members there are *expected*: members whose path is direct on that interface (no relay), whose node offers the capability, and which have accepted the sender's current key.
- **A node that owns several member destinations** is expected under the lowest-ranked of them only.
- **Every other member gets a stage-1 copy at once.**
- **An expected member that misses the deadline** (decision 5) gets a stage-1 copy then.

So every member is still delivered to, at worst later than in stage 1. A member whose proof was lost receives the message twice (decision 7).

### 5. Proofs and their slots

**Every expected member proves the packet,** whatever `prove_deliveries` says: that setting is about single packets, and stage 2 can't work without proofs.
- **The proof** is the implicit proof a single packet gets, the member's signature over the packet's hash, plus a 1-byte rank: the member's place among the packet's expected members, in ascending order of their destinations.
- **The sender checks each proof** against that member's identity only: at most one signature check per proof, at most one proof counted per expected member.
- **Proofs are Kouneli-only meaning,** since the reference doesn't prove group packets.

**When the proofs go: in slots.**
- **Each expected member replies in the slot of its rank** after the packet ends, listening first. Ranks run over expected members only, so no slot stands empty.
- **The sender sets the slot length** and carries it in the packet: a proof's airtime at its own LoRa settings, plus its turnaround, plus a 20 ms guard. Members use the sender's value, not their own, so a member with another turnaround or coding rate can't drift out of step.
- **A member checks the slot length is plausible,** between its own proof airtime plus turnaround and four times that. It doesn't prove a packet whose slot length falls outside.
- **If the channel is busy when its slot begins,** the member waits until it clears, as listening first does. It gives up if its slot has passed by then, and its fallback copy follows.
- **The deadline** is when the packet ends, plus one slot per expected member, plus a margin: the access rule's longest backoff (1.6 s) and one more slot.

**The sender stays silent on that interface** until the deadline. It holds its next transmissions there, its own proofs and announces included, since it can't hear proofs while it transmits. That's up to about 26 s at SF10 with 20 expected members.

**The alternative: spread replies.** Each member waits a random delay over a window the sender sets, then listens first. That needs no shared slot length and no ranks. But in the simulator it missed a few proofs out of 20 on about half the seeds, even with a window of 1.5 slots a member, where slots missed none. If item 16 shows real radios' jitter beyond the 20 ms guard, which slots depend on, spread replaces slots.

§11's "evaluate deterministic transmit slots" is answered: evaluated, and recommended.

**Bounds on proofs.**
- **One group send at a time** waits for proofs on each interface, since the sender is silent until its deadline. Its proof tracking holds at most 63 entries.
- **A member spends at most a quarter of its hourly airtime allowance** on group proofs, across all senders, and drops proofs beyond that, unanswered; fallback copies follow.
  - Any member holding a sender's key can forge packets under it, and make every expected member prove them.
  - This caps what one faulty member can cost the others at a quarter of their airtime, which still leaves them their votes.
  - At SF10 and 1%, that's about 10 proofs an hour.

### 6. Receipts

- **A covered member's receipt** waits until the deadline, not D61's 10 s proof wait. It's settled by the member's proof, or by the proof of its stage-1 copy if it needed one. Other members' results are as in stage 1.
- **`max_payload` for a group** stays the smallest among the members, since stragglers get single packets.
- **Group sends still don't hold.**

### 7. Duplicates

A member whose proof was lost receives both the group packet and its fallback copy, which have different hashes. The alternatives:
- **Allow it, and say so (recommended).** §12's rule text gains: a group send's message may reach a member more than once, as a held send's may. Ithrane's signed messages make that harmless.
- **Deduplicate at the receiver,** with a message id in an Kouneli-mode header inside the stage-1 copy. That changes what a copy to a capable member carries, for little gain.

### 8. Kouneli mode

- **The capability:** bit 0 of version 1, *groups*. The node takes key messages and accepts keys, opens group packets, and proves them as decision 5 says.
- **It ships Kouneli mode,** as ADR 0013's decision 5 says the first capability does:
  - the 7-byte app-data field;
  - `ami.node`, announced every 6 hours;
  - the message header;
  - their fuzz targets.
- **New `ami.node` message types:** the key message and the key-accepted message.

### 9. Bounds

- **Keys held:** at most a current and a previous key per sender per group. With at most 64 members a group and 16 groups a node, that's 2,048 keys, each 64 bytes, with a 64-counter replay window each.
- **Keys a node makes:** one per group it sends to, at most 16, with each member's acceptance and identity.
- **Key messages:**
  - the acceptance state is bounded;
  - signature checks on `ami.node` have their own per-interface and node budgets (ADR 0013);
  - these messages wait in their own bounded queue.
- **Group packets:** counted against the arrival interface's inbound budget, MAC checks included.
- **Group proofs:** at most a quarter of the member's hourly airtime (decision 5).

## Recommendation

Decisions 1 to 9 as written: a key per sender with acceptance and retries, trust anchored in each member's definition, a counter and an expected map inside the packet, replies in slots whose length the sender sets, the sender's silence until the deadline, fallback copies, a proof budget, and duplicates allowed. It ships Kouneli mode, in two parts:

1. **`ami.node`, the capability field, and key messages with their acceptance.** Nothing is sent as a group packet yet. Interop tests check that the reference takes the announces.
2. **Group packets, proofs in slots and fallback copies.** The simulator's committee tests (D85) run over LoRa with nodes. They should show the sender's airtime near one transmission, every member delivered to, and every expected member proven by the deadline.

## Consequences

- **A §11 patch:**
  - stage 2 as decided;
  - the exact layouts of the key message, key-accepted message, group packet and group proof, written with part 1;
  - the slot length, ranks, deadline and the sender's silence;
  - the proof budget;
  - LoRa interfaces only;
  - the *groups* capability.

  Its wording also changes in two places:
  - "signed membership list" becomes: each member's application defines the list, and it never leaves the node;
  - the sentence that a group send "needs no negotiation" holds only for stage 1.
- **A §12 patch, rule text only:**
  - group packets are proven whatever `prove_deliveries` says;
  - a group send's message may reach a member more than once.
- **Invariants, proposed for the human:**
  - **GROUP-1 changes** to: "A group send tries every member but the node's own destinations, by one group packet to the members it expects on an interface, a copy to each other member, and a copy to each expected member that doesn't prove the packet by the deadline; and one member's failure never stops the others."
  - **GROUP-2:** a member accepts a key only for a group it defined, only from the identity behind one of that group's member destinations, never one older than a key it holds, and never a key message meant for another member.
  - **GROUP-3:** an expected member that doesn't prove a group packet by the deadline gets a stage-1 copy.
  - **GROUP-4:** a group packet is never forwarded, never sent on an interface that refuses encryption, and never delivered twice under one key and counter.
  - **GROUP-5:** a sender sends nothing on an interface between its group packet and that packet's deadline, and a member spends no more than a quarter of its hourly airtime allowance on group proofs.
  - **RES-1** gains tests for the key tables, the replay windows and the proof tracking.
  - **CRYPTO-1** gains a test that no group packet goes out on a plain interface.
- **Fuzz targets:** the key message, the key-accepted message, the group packet's token contents, and Kouneli mode's app-data field and message header.
- **Ithrane:**
  - **Nothing in its code needs to change to benefit:** it already defines committees as groups and calls `send_group`.
  - **Its timeouts must allow the deadline and a fallback copy.** At SF10 with 21 members, a proposal's members are proven within about 26 s, and a straggler's copy takes about 4.4 s more, plus its own proof.
  - **Its `prove_deliveries(false)`** keeps applying to single packets. Its nodes do prove group packets while they offer the capability.
- **The bindings:** nothing to change.

## Not verified

- **The reference's group destinations,** from its source only. Stage 2's packets are Kouneli-only, and reference nodes that aren't members should ignore them, but the interop rig should observe both before part 2 ships.
- **Every figure is simulated:** one channel, every node in range of every other, no capture, a guessed turnaround and split (D82, D85). The ten seeds vary both the channel's and the members' randomness. Item 16 measures real radios, including whether members hear a packet end within the 20 ms guard of each other, which slots depend on. Over Bluetooth serial (§7) the host learns of it later.
- **Hidden members:** a member that hears the sender but not other members can't sense their proofs. Slots keep proofs apart in time, but the simulator didn't test it.
- **The key and acceptance message sizes, and the duty-cycle budget,** are estimates from the formats above, not measurements.
- **Privacy:**
  - There's no forward secrecy. A member whose identity key is compromised exposes every group key sent to it.
  - Proofs reveal to anyone listening which identities belong to the group.
  - The `GroupId` travels in the clear and can be computed from the members' public destinations, so an observer can confirm a guessed committee.
- **A node on two shared interfaces** with the same members sends the same bytes on each; the duplicate cache and the counter window drop the second.
