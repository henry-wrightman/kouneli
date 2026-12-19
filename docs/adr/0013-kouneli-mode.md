# ADR 0013: Kouneli mode, and how peers learn of it

Status: accepted (2026-11-21, the human), Phase 3 item 3. Kouneli won't make stamps (ADR 0019), so what follows about adding one no longer applies. It takes effect with the human's spec §8 and §11 patch, a protected change (D78).

## Context

**What the spec says.**
- §11: extensions "are versioned and negotiated per peer. A peer that doesn't support them still interoperates in compatibility mode."
- §4: a `native` mode with Kouneli's own wire format comes "later, if needed", only where Ithrane needs something the protocol can't carry.

Nothing says how a peer learns that another speaks Kouneli mode.

**What needs it.** Nothing on the wire is Kouneli-only today: priority classes, frame sizes and link quality are local to each node. Two accepted decisions have later stages that do:
- **Group delivery's stage 2** (ADR 0011, D76): one transmission to the members who hear the sender directly needs a group key handed to each member and replaced when membership changes, and a way for members to prove a group packet. The packet itself can be the reference's group type, with an address derived from the `GroupId`.
- **Store-and-forward's stage 2** (ADR 0012, D77): custody at store nodes needs a hand-off, a custody proof, and collection.

Both are messages between Kouneli nodes. Neither needs a new packet format.

**What the reference does with app data** (read from its source, 1.6.0; ADR 0004).
- An announce's app data is signed with it, and the reference hands it to applications. Nothing else in the reference parses or limits it.
- With stamping on, the default, the reference reads a stamp only from the last 18 bytes of app data. It does so only when app data is at least 18 bytes long and the byte 18 from the end is its marker, `0xC1`. It strips the stamp only when the stamp is valid, so readers can see trailing stamp bytes.
- With enforcement on, it drops announces without a stamp, Kouneli's among them, today and whatever their app data.
- Kouneli announces with no app data today, and ignores others'.

**How a path request travels.**
- Kouneli answers a path request for its own destination with the announce it last sent there.
- A reference transport node in its default mode passes on a request for a destination it doesn't know only on access-point, gateway, roaming, boundary or internal interfaces, or with recursive path requests turned on. Neither is the default.
- A peer whose path has expired, and that still has the answering announce in its seen cache, takes the answer as a duplicate and gets no path. Timer announces are fresh, so they don't meet this.

**What announces cost on LoRa.** An Kouneli announce is about 167 bytes, about 1.56 s on air at SF10 by the time-on-air formula (as in ADR 0011). Every 10 minutes, that is 9.4 s of the 36 s an hour a 1% duty cycle allows, for each announced destination.

## Options

- **A. Say it in the announces a node already makes,** and talk to a per-node destination announced only in answer to path requests. Cheapest on air, but a request for that destination dies at the first reference transport node in its default mode, so it can't be relied on.
- **B. Say it in the announces a node already makes, and announce a per-node destination rarely.** As A, plus that destination is announced on a slow timer, so transport nodes learn its path.
- **C. Announce a per-node destination as often as others,** with the capabilities only in its app data. Simple, but on LoRa it is another quarter of the hour's airtime at 1%.
- **D. Negotiate on each link,** in an exchange when the link opens. It needs a link for every pair before anything is known, and a reference peer would see unknown data on its link.
- **E. A native wire format** (§4). New packet types, which reference relays wouldn't carry. Nothing needs it.

## Decision

1. **Kouneli mode is messages between Kouneli nodes, carried in ordinary packets** (option B). Reference relays carry them like any traffic. Native mode (§4) stays deferred; nothing in items 1 and 2 needs it.
2. **Peers learn it from app data.**
   - **The bytes.** A node that offers Kouneli mode starts the app data of every announce it makes with 7 bytes, at offset 0: `0x00`, the ASCII bytes `ami`, a version byte (1), and a 16-bit set of capabilities, most significant byte first.
     - The leading zero keeps the field unlikely in text app data.
     - At 7 bytes it is far under the 18 the reference reads for a stamp. If Kouneli makes stamps later, the stamp goes after it, last, where the reference looks; readers take only the first 7 bytes.
   - **Newest wins.** A peer's capabilities are those in the newest announce from its identity, on any of its destinations, by emission time.
     - That needs emission times that increase per identity, not only per destination as §8 asks. Kouneli's emission counter is already one per node, and the patch makes it a rule for nodes that offer Kouneli mode.
     - On a tie, the announce heard last counts.
     - An announce whose app data doesn't start with the field means no capabilities: Kouneli mode is off toward that peer.
   - **Versions.** The version changes only if the field's or the messages' encoding changes. Within a version, a bit's meaning never changes: new capabilities take new bits, and unknown bits are ignored. A reader that meets a higher version than it knows takes no capabilities from that announce.
   - **Bounds.** Kept per identity, at most one entry per remembered destination (16,384).
   - **Trust.**
     - The field is signed with the announce, so a relay can't add or change it. §8's emission rule keeps an older announce from rolling it back.
     - A relay could hide it in one case only: if Kouneli ever adds ratchets, whose presence is flagged outside the signature. Ratchets are deferred, and their decision must close this.
   - **Fingerprinting.** Every announce, Ithrane's among them, shows that the node runs Kouneli and what it offers. That is the price of finding peers without a round trip.
3. **Kouneli-mode messages go to `ami.node`.**
   - **The address.** Each node registers `ami.node`, a destination named `ami` with the aspect `node`, under its own identity. Its address follows from the identity's keys (§5), so any peer that heard one of the node's announces can compute it.
   - **Announcing.**
     - On a slow timer, every 6 hours, so transport nodes learn its path. That is about 0.26 s of airtime an hour at SF10, and paths last 7 days.
     - Not when an interface opens.
     - In answer to a path request, always with a freshly signed announce, so a peer whose path expired isn't refused it as a duplicate. Answers stay limited to one per interface per minute, as now.
   - **Asking.** A peer asks for a path to it when it has none, and again when an attempt to reach it goes unanswered.
   - **The message.** Each message starts with a version byte and a type byte. A message of an unknown version or type is dropped and counted.
   - **Kept apart.** Messages to `ami.node` never reach application streams, and the destination can't be subscribed to.
   - **Senders.** A message that changes state, such as a group key or a custody hand-off, names and proves its sender. Either it travels on a link whose initiator has identified itself, or it carries the sender's signature over its contents and a time or sequence that can't be replayed. Each stage's ADR chooses which.
   - **Bounds.**
     - The replay state is bounded, and written only after the signature checks out.
     - Signature checks on `ami.node` messages have a budget per interface and per node, as D63 gives proofs.
     - Messages wait in their own bounded queue.
4. **Capabilities are added by the decisions that use them.** Version 1 defines none yet. Group delivery's stage 2 and store-and-forward's stage 2 each claim a bit in their own ADR, with the messages they define. A node advertises a bit only once it implements it.
5. **Nothing ships until the first capability does.** The 7 bytes and `ami.node` arrive with it, so announces don't change for nothing.

## Consequences

- **A §8 and §11 patch:**
  - §8: emission times increase per identity for nodes that offer Kouneli mode;
  - §11: the field and the newest-announce rule, `ami.node` and its announcing, the message header, and that native mode stays deferred.
- **Tests, when the first capability lands:**
  - the field at offset 0 on every announce, with a stamp after it once Kouneli stamps;
  - a peer read as offering nothing when the field is missing;
  - unknown bits, and higher versions;
  - an older announce that can't roll the capabilities back;
  - `ami.node` announced every 6 hours and not when an interface opens;
  - a path answer freshly signed, reaching a peer whose path expired;
  - unknown message types dropped;
  - `ami.node` messages kept from application streams;
  - interop tests that the reference takes Kouneli's announces with stamping on, and that a reference transport node relays `ami.node`'s announce and carries messages to it.

  With enforcement on, the reference drops Kouneli's announces until Kouneli stamps, field or not, as today.
- **A fuzz target** for the app-data reader and for `ami.node`'s message header (§15).
- **Ithrane:** nothing to change. Kouneli mode is below the API.
- **The bindings:** nothing to change.

## Not verified

- **How the reference treats an Kouneli announce carrying the field.** It is a valid announce with app data, which the reference takes today with other app data. The interop rig checks it when the field ships.
- **`ami.node` across reference transport nodes.** Reached through its 6-hourly announce: not yet run.
- **The announce airtime figures.** Estimated, not measured. They also say the 10-minute announce interval needs a look on LoRa (Phase 3 items 16 and 20).
