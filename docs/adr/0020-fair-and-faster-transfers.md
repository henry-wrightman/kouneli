# ADR 0020: Fair transfers, then faster ones

Status: part 1 accepted (2026-12-24, the human; D146): options 1a, 1b, 2a and 2b, with a byte-share floor added to 1a. Option 1c was built and then dropped after review: a receiver knows only its own interface, so it would cut off a radio node's necessary transfer relayed onto TCP, and it raised an attacker's cost little (D146). Part 2 accepted (2026-12-24, the human; D147): options 3a, 3b and 3c. 3b was built as covered checks rather than a cap: a cap would let two forgeries of each transmission leave the real acknowledgement unchecked, so the own-link budgets stay as they are. Review added a bound on messages held far ahead, narrowing without a frame, and one covered check rather than two (D147). Measured for 1 MiB: about 470 KiB/s on loopback and 200 KiB/s at 100 ms, from 34 and 22; for 4 MiB, 336–384 and 211. The Pi CPU measurement is still owed. D148 corrects faults a later review found in part 2: when links close for gaps, and how retries behave when the two windows disagree. Asked for by Ithrane's zone serving (its D-56 and `p3-zone-serving.md` §§2, 3, 7): global members fetch a cut-off zone's blocks as transfers of up to 256 KiB before the zone is paid.

## Context

Findings 1 and 2 came from a review of Ithrane's move to Kouneli. I checked them against main at 98796ea by reading the code. No test shows them yet; writing those tests comes first in the build. The speeds are Ithrane's measurements, one run each; I haven't repeated them.

### 1. A stranger can block every incoming transfer

`Reassembly` (D26) reserves a transfer's stated size when its start arrives, before any data, and its limits are per link: 4 transfers and 8 MiB per link, 32 transfers and 32 MiB in all. Links are anonymous (D25), and one connection can hold many of them.

- **Bytes.** Four links each state 8 MiB and take all 32 MiB. A chunk resets the 120-second stall timer. A transfer may take 120 s plus its size at 512 B/s, so one byte every two minutes holds 8 MiB for about 4.6 hours.
- **Places.** Eight links with four tiny transfers each take all 32 places. A tiny transfer times out after 2 minutes, but starting another costs one frame.
- **Who it hurts.** Every other peer is refused while the room is held, so a member can't fetch any zone's blocks. D26 already noted the gap: "a peer with four links can reserve the whole 32 MiB".

### 2. A transfer crowds out other traffic on its connection

Each TCP connection is an interface with its own budget of 100 packets a second (D30, D59), so this hurts only traffic on the same connection: the same peer's messages, or traffic through the same relay.

- **The receiver's budget.** At the start of each second, a flow claims what it asked for in the previous second, up to a fair share (D59). A transfer asks for about all 100, so a flow that was quiet in the previous second gets only what nobody claimed. That is usually nothing. A refused link message is sent again; a refused single packet is lost.
- **The sender's window.** A node's messages to a peer share the link and its window of 8 with its transfer to that peer (D137). While the window is full, a message goes as a single packet, and so can hit the refusal above. A vote sent beside a transfer can be lost.

### 3. Speed

| Limit | What it protects | What it caps |
| --- | --- | --- |
| Inbound budget: 100 packets/s per interface (D30, D59) | The receiver's CPU, spent before anything is opened. Each link message costs a decryption and a signed acknowledgement; a link request costs key agreement and a signature | About 40 KiB/s per connection |
| Signature checks on the node's own links: 100/s per interface and 400/s per node (D62, D63) | The sender's CPU. Anyone who has heard a message's hash can forge an acknowledgement for it, and each one costs an Ed25519 check | About 40 KiB/s per connection, and about 150 KiB/s for everyone together |
| Window: 8 messages each way (D24, D60) | Memory per link, and acceptance by receivers that take only 8 | 8 × 404 B per round trip: about 31 KiB/s at 100 ms |

Ithrane measured 36 KiB/s on loopback, 39 KiB/s with only the first limit raised to 2,000, and 614 KiB/s with both raised. Its worst case is 240 MB for a full zone's day, which it wants within 10 minutes: about 400 KB/s. It can fetch from up to 4 connections at once.

## Options and recommendations

### 1. Fairness between links (taken: 1a and 1b; 1c dropped; 1d later if needed)

- **1a. Fair-share eviction.** When a start doesn't fit, the receiver drops a transfer from the link that is furthest over its fair share: the limit divided by the links with a transfer in progress, counting the newcomer. A link holding no more than a hundredth of the byte limit is never over its share, so an honest 256 KiB piece is safe however many links there are. It drops that link's transfer with the least progress and tells its sender. A link at or under its share is never dropped. A link with nothing in progress therefore always gets a place and its share of the bytes, unless every link is at its share.
- **1b. More places, same bytes.** 32 places in all becomes 128, and 4 per link stays. A place costs about 100 bytes until data arrives; the 32 MiB byte limit is what bounds memory, and it doesn't change. Locking everyone out with 1a then takes 128 links each holding a transfer, not 8.
- **1c. Progress, not size, sets the deadline.** *Dropped after review (D146); kept here as proposed.* At each check, a transfer must have received at least its minimum rate times the time since it started, less a 30-second grace period. Under 1 Mbit/s the D26 rules stay as they are, since this one would cut LoRa transfers short. On faster interfaces the minimum is 1 KiB/s. (First proposed as 4 KiB/s; one relay's connection carries about 40 KiB/s today, so that would drop honest transfers once more than ten share it.) Trickling one byte at a time then holds a place for about 30 seconds, not hours. Holding the room needs real traffic, and 1a counts it against that link's share.
- **1d. Reserved room for peers the application names.** Ithrane's global members are known identities. If links could prove who started them (D25 leaves this open), Ithrane could list its members, and they would get room no stranger can take. This needs a new packet and a §12 API change. It is the only option here that stops a stranger who opens hundreds of links. It's a bigger piece of work, so I'd wait to see whether 1a and 1b are enough.
- **Rejected: reserve only what has arrived.** Stated sizes are what keep memory bounded before allocation (D8, D26). Reserving as data arrives would let 32 MiB be promised several times over.

**Threats considered.** Many links from one host: the link table allows 768 links started by peers, each a flow and a share. With 1a and 1b, keeping out a transfer within a hundredth of the bytes takes 100 links or more, though each needs to send little. Before, it took 32 tiny frames every two minutes. An attacker could also try to get an honest transfer evicted, but 1a drops only from links over their share, and an honest member with one 256 KiB piece is under it. A transfer above a hundredth of the bytes can be over its share once more links hold transfers, and then dropped; its sender sees `Unconfirmed` and sends again.

### 2. Votes beside a transfer (recommended: 2a and 2b)

- **2a. Room for flows that were quiet.** Claims add up to at most 90% of the budget, leaving at least 5 packets a second for flows with no claim. A single packet from a quiet flow then gets through beside a running transfer. A flood of junk single packets can still fill that room, as it can fill the anonymous flow today (D59).
- **2b. Messages keep window space.** A transfer uses at most the window less 2, so a message to the same peer goes on the link, in its own class, ahead of the transfer's lower class (D70), and is sent again if lost. It no longer falls back to a single packet.
- **Not needed: separate classes within a link.** The sender already sends `consensus` ahead of `sync` and `bulk` by weight (D70). The losses come from the window and the receiver's budget, which 2a and 2b fix.

**Threats considered.** 2a gives away up to 10 packets a second of a busy link's claim. Nobody gains more CPU, because the total stays the same. 2b slows a transfer by a quarter at the window of 8, which matters less once 3c widens the window.

### 3. Speed on fast interfaces (recommended: 3a, 3b and 3c; 3d and 3e later)

Nothing changes on interfaces under 1 Mbit/s, so radios keep 100 packets a second, a window of 8 and the 512 B/s minimum.

- **3a. Budgets scale with the interface, under a node-wide cap.** Interfaces of 1 Mbit/s or more get 1,000 packets a second. A new node-wide cap of 4,000 a second is shared between interfaces by the same claim rule (D59). Today nothing caps the total: a stranger holding many connections (bounded by ADR 0017's listener limits) costs 100 a second per connection. With the cap, the worst case is lower than now once a stranger holds more than 40 connections. At 4,000 a second, the CPU a stranger can force is roughly 4,000 decryptions and signatures a second. That is an estimate, around a tenth of a desktop core and several times that on a Pi-class board; I'd measure it on the Pi before settling the number.
- **3b. Acknowledgement checks are tied to what the node sent.** An acknowledgement already costs a check only if it names a message the node is awaiting (D63). Add a limit: at most 2 checks per transmission of that message. Then forged acknowledgements can cost at most what the node itself chose to send, and the own-links budget can follow 3a: 1,000 a second per fast interface and 4,000 per node. Delivery proofs passed back for others keep their current budgets.
- **3c. A wider window, agreed per link.** A receiver that can take more than 8 says so with a new transfer frame, 0x06 *window*, which gives the span it accepts. The receiver accepts up to 64, and only on links carrying a transfer. Memory for messages waiting on a gap is then at most 64 × 409 B per such link, about 3.3 MiB with 128 transfers. The sender starts at 8, grows by one per acknowledgement up to what the receiver allows, and halves the window after a retry. A peer that never sends the frame, such as an older Kouneli or `rns` 1.6.0, keeps 8. The frame is in Kouneli's own transfer layer (D26), which only Kouneli speaks, so the wire format stays the same (ADR 0019).
- **3d. Bigger messages on fast links.** 404 bytes per message means one signature per 404 bytes. Messages of several KiB on TCP would cut CPU and packets by ten or more. This changes the wire format, so ADR 0019 first requires a way for nodes to tell the formats apart. It's for later.
- **3e. Cheaper acknowledgements for chunks.** Chunks could be acknowledged with the link's MAC, keeping only the transfer's final *received* frame signed. That still meets §10's signed receipts, but changes how link messages are acknowledged. It's for later.

**Expected speeds, estimated, not measured.** Per connection, about 400 KiB/s on loopback (capped by the budget) and about 250 KiB/s at a 100 ms round trip (capped by the window of 64). Ithrane's 4 connections would then carry 240 MB in about 4 minutes at 100 ms, if all four run at full speed. One connection alone would take about 16 minutes at 100 ms, so 3d or 3e would be needed for one connection to meet 10 minutes.

**Threats considered.** CPU, covered by 3a's cap and 3b's tie to the node's own sends. Memory, covered by 3c's limit to links with a transfer, and 1b's places cost little. Floods on slow links can't get worse, since nothing below 1 Mbit/s changes. Widening the window doesn't let a stranger spend more of a receiver's budget, because the budget still counts every packet.

## What changes where

- **Code:** `kouneli-transfer` (1a, 1b), `kouneli-node` (2a, 2b, 3a, sending 3c), `kouneli-route` (3a, 3b), `kouneli-link` (3b, 3c). Every one of these needs the human to merge after an adversarial review.
- **Spec (protected, by the human's patch):** a §13 bullet that a peer can't keep others from starting transfers, and that budgets and windows scale with the interface above 1 Mbit/s. §12 doesn't change for 1 to 3; 1d would change it.
- **Invariants (protected):** a RES invariant that one link can't keep another from starting a transfer, and a PRIO invariant that a consensus message gets through beside a running transfer.
- **Decision register:** D8's table, D26, D59, D63 and D137, each pointing to this ADR.

## Order and tests

1. **Fairness first (1a, 1b, 2a, 2b), with no speed changes.** Failing tests first: a stranger's links that fill every place and byte don't stop a new link's 256 KiB transfer; a single packet from a quiet flow gets through beside a link that used the whole budget; a consensus message sent beside a running transfer arrives.
2. **Speed (3a to 3c).** A speed test that takes about a minute: one 1 MiB transfer on loopback and through an in-process TCP relay that adds 50 ms each way. It reports both speeds before and after. Plus tests that slow interfaces keep their limits, and that forged acknowledgements cost no more than the node sent.
3. Each part gets an adversarial review, `just gate`, and the Pi CPU measurement for 3a's numbers.

## Not verified

- Findings 1 and 2 are from reading the code; the tests in step 1 will show them.
- Every speed and CPU figure for the recommended options is an estimate.
- I haven't checked Ithrane's numbers or code, beyond its proposal's §§2, 3 and 7.
