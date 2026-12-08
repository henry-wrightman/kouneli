# ADR 0012: Store-and-forward

Status: accepted (2026-11-21, the human), Phase 3 item 2. It takes effect with the human's spec §10, §12 and §13 patch, a protected change shared with Ithrane (D77).

## Context

**What the spec asks.**
- §1, goal 3: "Store-and-forward delivery to nodes that are offline or out of range."
- §10: "Messages held by relay nodes until the recipient appears, with size and time limits."
- §13: relays cap storage per destination and in total, and drop expired messages.
- §16, Phase 3's gate: Ithrane zone traffic in a field test, "including delivery to a node that was out of range".

**What Ithrane needs.** Its spec never names store-and-forward, but:
- Phones "may use LoRa only" and come and go.
- A phone sends spends to an operator, and the operator's receipts go back to the payer and the recipient.
- Settlements follow a zone's recovery, and zones reconcile "when links return".
- Consensus messages are no use late: a proposal for a view that has passed is noise. Ithrane's catch-up sync already recovers a validator that was away.
- Ithrane makes its messages idempotent: spend IDs, settlement by budget, sequence and spend ID (its §8), and nonces on requests. A message that arrives twice does no harm.

So what needs holding is the traffic between phones and zone boxes, chosen per message type, and it goes mostly to and from boxes that are always on.

**What Kouneli does today.**
- **Sends.** `send` returns `NoPath` when no path is known, and then asks for a path, at most once per 15 s for a destination. Nothing asks again unless the application sends again.
- **Paths.** A path lasts 7 days by default, at most 30 (D13 keeps paths in memory). So a recipient that has gone out of range usually still has one: the send goes out, no proof comes, and the receipt is `Unconfirmed`.
- **Proofs.** The 10 s proof wait counts from when the frame leaves, after up to 60 s in the queue (D61). It covers single packets only.
- **Links.** Links are on by default. A send to a destination with an open link goes over the link and settles by its acknowledgement; a single packet to one without a link also starts one, in `control`.
- **A phone that moved.** Its newer announce, arriving over more hops while its old path is still live, is `Kept`: the path doesn't change, and the engine doesn't act on the outcome. A path request is answered from the old announce. So sends follow the dead path until it expires. That holds for every send, not only held ones. *Since D83 the newer announce replaces the path, and relays that take it pass it on.*
- **Duplicates.** A receiver drops a packet whose hash it has seen, without proving it again. So resending the same bytes could never recover a lost proof.
- **No sender in a single packet.** It is encrypted to the recipient with an ephemeral key, so a relay holding one can't tell who sent it, and can't cap storage per sender.
- **Keys.** Sending needs the recipient's public keys, which come from its announce. The node remembers up to 16,384.
- **Announces.** A node announces every 10 minutes.

**What the reference has.** Nothing in its core: its store-and-forward is LXMF's propagation nodes, an application on top, which Kouneli doesn't implement.

## Options

- **A. Relays hold packets they can't forward.** No wire change, and the sender doesn't know.
  - It doesn't help in the usual case, where a stale path exists and the relay forwards the packet into the void.
  - Per-sender caps are impossible, so one sender can fill a relay.
  - The proof comes back only within the 60 s the relay remembers, so the sender reads `Unconfirmed` anyway.
- **B. The sender's node holds the message,** and sends it again when the recipient appears, until the recipient's proof arrives or the hold ends.
  - No wire change, against the reference too.
  - The caps are local, so they are simple.
  - Nothing new leaks: the message never leaves the sender until it is sent.
  - It needs the sender's node to stay up until the recipient returns. Zone boxes do; a phone holding a spend for a box does too, as long as the phone runs.
- **C. Custody at a store node.** The sender hands the message over an authenticated link to a node that holds it for the recipient, and keeps the recipient's proof for the sender.
  - The only option that works when sender and recipient are never up at the same time.
  - It needs Kouneli mode (Phase 3 item 3): a custody exchange, store-node discovery, and a way for the recipient to collect or be found.
  - Per-sender caps follow the link's identity.

## Decision

1. **The application asks, per message, through send options.** §12 gains:

   ```rust
   async fn send_with(&self, to: &Destination, class: Priority, payload: Bytes, options: &SendOptions)
       -> Result<SendReceipt, SendError>;
   ```

   - `SendOptions` is `#[non_exhaustive]`, built with `SendOptions::new()` and `.hold(Duration)`. Later options, such as stage 2's custody, need no new method.
   - `send` is `send_with` and no options, and is unchanged. So consensus traffic is never held. Ithrane would hold spends, receipts and settlements, for a time that fits each one's deadline.
   - No group form: committee traffic is consensus, which isn't held.
2. **Stage 1 is option B:** the holding table in `kouneli-delivery`, beside the receipts it settles, wired in by the node engine (`kouneli-node`) behind `Backend`, and the simulator's backend alike (§12). *(Placed in `kouneli-delivery` when that crate was split out of `kouneli-node` on 2026-11-21, before stage 1 was built.)*
   - **What's held.** The payload, not the packet. Each attempt is encrypted afresh, because a receiver never proves a hash it has seen.
   - **First attempt:** at once if a path and keys are known. Otherwise the message waits, and the hold asks for a path itself.
   - **Later attempts.** If no proof or acknowledgement comes, the message is sent again when an announce from the recipient arrives that is newer than the last attempt, whether the router took it as a new path or kept the old one.
     - The hold also asks for a path, at most every 5 minutes, while it waits.
     - Attempts are spaced at least one proof wait apart, doubling each time to at most an hour, and are at most 16 in all.
     - An attempt the queue refuses (`QueueFull`, `NotPermitted`) isn't counted, and is tried at the next trigger.
     - One trigger releases at most 4 of a destination's held messages, oldest first.
   - **Links.** An attempt goes over the recipient's link if one is open, and never opens one, so holding adds nothing to `control`. An attempt handed to a link is the link's until acknowledged or closed, even if the message settles first.
  - **Replays.** An announce releases messages only if it was made after any heard from the recipient while held for, so a replayed announce, even one the router keeps after its duplicate cache has moved on, releases nothing. *(Added when stage 1 was built, after its review.)*
   - **Receipts.**
     - The hold keeps one receipt per message, and every attempt's packet hash maps to it, so a late proof for an earlier attempt still counts while the message is held.
     - The receipt stays `Pending` while held. It becomes `Delivered` on the recipient's proof or the link's acknowledgement (§12). It becomes `Unconfirmed` when the hold ends, the attempts run out, or the node closes: at `close()`, not only when the driver stops.
   - **A moved recipient.** For a destination with held messages, a newer announce that the router kept counts as the recipient appearing, and the attempt goes along the newer announce's route.
     - That changes routing, so its rule and tests go to an adversarial review with the work.
     - It doesn't fix stale paths for ordinary sends. That is its own item in the Phase 3 checklist.
   - **Bounds** (spec §2, §13):
     - a hold above 7 days is cut to 7 days;
     - 32 held messages for each destination and 512 a node, each at most `max_payload` (382 bytes), so at most about 200 KB.

     A send past either bound returns a new `SendError::HoldFull`, meaning try later.
   - **More than once.**
     - A held message may arrive more than once, since a proof can be lost after its message arrived.
     - A recipient that never proves, because it doesn't prove deliveries or its stream is full, gets up to 16 copies, spread over at least the doubling spacing.

     §12 already says `Unconfirmed` doesn't mean lost; this adds that a held send can mean twice. Ithrane's messages are idempotent.
   - **Not kept across restarts,** like paths (D13). The application decides whether to send again.
3. **Stage 2 is option C,** only if the field test or Ithrane needs delivery between two ends that are never up together, such as phone to phone. It needs its own ADR, after item 3: who stores, how a sender finds one, custody and its proof, how the recipient collects, per-sender caps, and what a store node learns.
4. **Option A is not used.** It holds the wrong packets: those with no path, not those whose recipient has gone.

## Consequences

- **A §10, §12 and §13 patch:**
  - §10: messages held by the sender's node, and by store nodes if a later decision adds them;
  - §12: `send_with`, `SendOptions`, `SendError::HoldFull`, and the rules above;
  - §13: the sender-side bounds.
- **Ithrane, when it re-pins** (with group delivery, D76): its three `Network` implementations add `send_with`. `kz-sim` models holding with its partitions, and `kz-net` chooses per message type which to hold, and for how long.
- **The bindings:** `KouneliNetwork` gains `sendWith`, with the hold as `hold_ms: u64` as the bindings' other times are. `KouneliSendError` gains `HoldFull`, since the catch-all would read as `Unsupported`.
- **New invariants, proposed:**
  - **STORE-1:** a held message's receipt becomes `Delivered` only on the recipient's proof or its link's acknowledgement, and `Unconfirmed` once its hold ends; no attempt is made after either, and a single packet still queued for it is dropped. *(Narrowed when stage 1 was built: an attempt already handed to a link is the link's, which may still retransmit or deliver it until acknowledged or closed.)*
  - **STORE-2:** a node never holds more messages than its bounds, per destination or in all.

  The human adds them to `spec/invariants.toml` with stage 1's tests.
- **Tests:** simulator tests where the recipient is out of range for a while and comes back, over more hops than before; where it never comes back; where a proof is lost and the message arrives twice; where it never proves; and where one destination fills its share.
- **The field test** shows delivery to a node that was out of range with stage 1, as long as the sender stays up.

## Not verified

- **How soon a returning phone announces.** Every 10 minutes today, set for nodes that stay put; a phone may need to announce when it reconnects.
- **Whether Ithrane needs phone to phone** while both come and go, which decides stage 2.
- **What resending costs on LoRa.** Each attempt is a full encrypted packet. Held messages take their class's share (D70) and never open links, but the field test should look.
