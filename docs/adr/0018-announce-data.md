# ADR 0018: Application data in announces

Status: accepted (2026-11-29, the human), Phase 3 item 22 (D123). Kouneli won't make stamps (ADR 0019); the room kept for one below is unused. It adds to the §12 API shared with Ithrane, a protected change in both repositories: the human's spec §11 and §12 patch, with shared vectors. The wire format doesn't change.

## Context

**What Ithrane asked for.** Ithrane nodes find validators through a static peers file. Its peer-discovery proposal (Ithrane's `docs/proposals/peer-discovery.md` §3.3, its PR 132) replaces the file with a signed binding per validator, 121 bytes in a fixed layout: a version byte (never `0x00`), the validator's request key (32), its Kouneli identity (16), when the binding was made (`made_ms`, 8) and an Ed25519 signature by the request key (64). The network ID is signed but not sent, and the destination follows from the identity and Ithrane's aspect. Bindings are ordered by `made_ms` and go stale after 7 days. Ithrane can exchange bindings in its own messages over links it already has. Carried in the destination's own announce, a binding would replace most of that traffic and reach nodes that have never linked to the validator. Ithrane checks the binding itself; Kouneli would only carry the bytes. It isn't urgent: Ithrane's own exchange works without it.

**What Kouneli has now.**
- **Announces carry app data,** signed with the rest (spec §8, `kouneli-wire` `sign_announce`). The reference hands it to applications. It parses nothing else in it but a stamp in its last 18 bytes, which it makes by default and strips only when valid (ADR 0004, ADR 0013).
- **Only Kouneli mode uses it.** A node that offers Kouneli mode opens the app data of every announce it makes with a 7-byte field (§11, ADR 0013): `0x00`, `ami`, a version and 16 capability bits. Readers take the first 7 bytes and leave the rest alone.
- **The §12 API exposes neither side.** An application can't set its destination's app data, and can't learn which destinations have announced. `InboundMessage.from` stays `None` for single packets (D22) until links identify their initiator, so Ithrane treats packets as anonymous and checks the signatures on its requests (its D-30).
- **Room in an announce.** A payload may be 465 bytes (MTU 500 less a 35-byte header with a transport ID). The fixed part is 148: keys 64, name hash 10, random hash 10, signature 64.
- **The context flag isn't signed (D19).** The signed bytes are the same whether the 32 bytes after the random hash count as a ratchet or as the start of the app data, so an on-path attacker can move them between the two. Kouneli sends no ratchets.
- **Limits on hearing announces:** per-interface and node-wide signature checks before verification. After it, routing charges a new or replacing announce to one routing change a minute per identity, with a burst of 5, across all its destinations, and to 30 new destinations a minute per interface (§8, §13, D20). A `Kept` announce (later, but on a lower-ranked interface, D83) isn't charged or recorded as seen.
- **A node's own announces:** a destination is announced when it is registered, when an interface opens and every 10 minutes, all of the node's destinations together; `ami.node` every 6 hours. A path request is answered with the last announce sent on that interface. Own announces leave ahead of every class and outside the 2% announce budget, which binds only relayed ones (D21, D30).

## Decisions

### 1. An application sets the data its destination announces

- **Choice:** `fn set_announce_data(&self, aspect: &Aspect, data: Bytes) -> Result<(), AnnounceDataError>` on `Network`. It may be called before `subscribe`: the data is kept and goes in the destination's first announce when `subscribe` registers it, so a restarted node never announces without it first. Empty data clears it. It is held in memory only; the application sets it again after a restart.
- **Refused, not cut short:**
  - **more than 256 bytes** (`ANNOUNCE_DATA_MAX`), as `TooLarge { max }`;
  - **data opening with the field's 4 magic bytes,** `0x00 a m i`, as `Reserved`, since a reader couldn't tell it from the field when this node doesn't offer Kouneli mode;
  - **`ami.node`,** Kouneli mode's, as `ReservedAspect`;
  - **data for more than 16 aspects** at once (`ANNOUNCE_DATA_ASPECTS_MAX`), as `TooManyAspects`;
  - **a closed node,** as `Closed`; a backend without it, as `Unsupported`.
- **Why 256:** Ithrane's binding is 121 bytes, and 256 leaves room for other applications' data. Every announce must still fit the fixed 148, the field's 7, an 18-byte stamp if Kouneli ever stamps (ADR 0013), and a 32-byte ratchet if Kouneli ever sends one: 461 of 465.
- **Clearing isn't revoking.** An announce without data says nothing about the old data, and a node that missed it keeps what it had. Ithrane's bindings go stale after 7 days for that.

### 2. The layout: the field, then the application's bytes

- **Choice:** the destination's announce carries the field (when the node offers Kouneli mode), then the application's data, then a stamp, last, once Kouneli stamps.
- **The field stays 7 bytes in every version.** §11 lets the version change with the field's encoding. A longer field would leave older readers unable to find where the application's bytes start, so a field of another length takes new magic bytes instead. A §11 rule to add.
- **Readers strip the field:** the application gets the bytes after it when the data opens with the magic, whatever the version, and all of it otherwise.
- **Trailing bytes aren't stripped yet.** A reference sender's stamp, and a ratchet from a sender that uses one (decision 3), reach the application as data. Once Kouneli stamps, it strips a trailing stamp only when valid, as the reference does. So **applications make their data self-delimiting,** with a length or a fixed layout, and ignore bytes after it.

### 3. An application hears announces for an aspect

- **Choice:** `fn announces(&self, aspect: &Aspect) -> Result<Announces, AnnounceDataError>` on `Network`. It gives a bounded stream of `HeardAnnounce { destination, identity: IdentityHash, emission_time: u64, data: Bytes }`. It covers announces whose name hash is the aspect's, from any identity but the node's own. It registers no destination. Handles to one aspect share one stream, as `subscribe`'s do, and the stream ends when the last is dropped. There are at most 16 streams on a node (`TooManyStreams`). `ami.node` is refused as `ReservedAspect`.
- **Which announces:** every verified announce for the aspect that is later, by emission time, than the last one the stream's node delivered for its destination. That holds whatever routing did with it, `RateLimited` included.
  - **Copies and older announces never come twice.** The node keeps the latest emission time delivered for each destination, for up to 4,096 destinations, dropping the one updated longest ago. A `Kept` announce heard again, or its copy later `Replaced` on a better interface, is a copy.
  - **Why past routing's limit:** routing's per-identity rate is shared by every announce of an identity, replays included. With the victim's path gone, an attacker replaying a victim's older announces in order spends its burst, and the genuine one is then `RateLimited`. Taking the stream past that limit keeps replays from hiding a newer announce. The stream is still bounded by the signature-check budgets that every announce passes first, and one identity has only one destination per aspect.
  - **The data is the signed bytes after the random hash:** a ratchet, if the flag says there is one, then the app data, with the field then stripped as in decision 2. Both of D19's readings give the same bytes, so a relay can't change what the application sees, only keep the announce from it. If Kouneli ever uses ratchets, this is revisited with D19's downgrade rule.
- **Bounds:**
  - 256 announces held per stream, each with at most 349 bytes of data (465 − 148 + 32), about 100 KB a stream.
  - A newer announce for a destination already waiting replaces it in place. When the stream is full, the oldest goes and is counted.
  - Announce streams have their own bounds, apart from the total that message streams share (§12), so neither can starve the other.
  - A flood of fresh identities at the signature budget (20 a second per interface) can still push genuine announces out of a stream nobody drains. The application drains it promptly, and Ithrane's own exchange is the fallback.
- **Not promised:**
  - **Order across destinations, or freshness after the 4,096 are exceeded:** an evicted destination's older announce may then be delivered again. The application orders by `emission_time`, which is signed and increases per identity for nodes in Kouneli mode (§8), or by its own data.
  - **That the data is about this destination:** Kouneli checked only that the identity's key signed it. Anyone may copy another's binding into an announce of their own. The application checks that the data names `HeardAnnounce`'s identity and destination, then its own signature.
  - **Every announce sent:** a node hears only those that reach it, and budgets drop some under load.

### 4. A change is announced at once, within the identity's pace

- **Choice:** setting or clearing data for a registered destination signs a fresh announce of it on every interface, as soon as the node's own pace allows. Changes before then go out together. The 10-minute timer and new interfaces then carry it as any announce.
- **The pace is per identity,** matching receivers' default: a burst of 5 fresh signatures, refilling at one a minute. Every announce the node signs takes from it: registering, the timer, interfaces opening and `ami.node`. Only a change waits for it; the others go as now.
- **Why:** receivers charge one routing change a minute per identity, across all its destinations. Changes paced only per destination would be refused far away whenever the identity has several destinations or interfaces keep opening.
- **What it doesn't cover:**
  - a node with more than 5 destinations already exceeds receivers' burst on each 10-minute round, as now;
  - a peer that reconnects makes the node sign again for it (D33), which spends the pace.
- **Until the change goes out,** a path request is answered with the last announce sent on its interface, with the old data.

## Costs

- **Airtime.** Relays forward the one signed announce everywhere, so the data can't be left off radios. With 256 bytes of data the packet is about 430 bytes instead of 174. On LoRa, whose frames carry 255 bytes, that is two frames instead of one, so it takes more airtime and is lost more often. Ithrane's 121-byte binding makes it about 300 bytes, still two frames. The node's own announces don't wait for the announce budget (D30), but relays' copies do. Ithrane's default is that only nodes with no radio interface set announce data, leaving radio-only zones to its own exchange. It could also announce from a destination that only its IP-connected validators use: Ithrane derives the destination it checks from the binding's identity and its aspect. Revisit with item 16's radio measurements.
- **Privacy.** Data in an announce is public to every node it reaches, as the destination already is.
- **Kouneli's code:**
  - `kouneli-types`: `HeardAnnounce`, `AnnounceDataError` and the limits;
  - `kouneli-core`: the trait, `Backend` and the streams;
  - `kouneli-mode`: stripping the field;
  - `kouneli-node`: data per destination, the feed from `take_announce`, its high-water marks, and the pace;
  - the runner and `kouneli-sim`.

  `kouneli-wire` doesn't change. The FFI and Kotlin sides can follow when Ithrane runs on a phone.
- **The spec (the human's patch):**
  - §11: the field's fixed length and the reserved prefix;
  - §12: both methods, `HeardAnnounce` and `AnnounceDataError`, the stream's delivery, replacement and drop rules, and its bounds apart from the message total;
  - shared vectors in `spec/vectors/` for the layout and the stripping.

## Not proposed

- **Different data per interface,** such as none on radios: relays forward the one signed announce everywhere.
- **Kouneli checking the data,** such as a signature inside it: that's the application's, and other applications need other checks.
- **Persisting the data:** the application already holds what it announces, and sets it before subscribing.

## Order

1 and 2 with their tests, then 3, then 4, after the human's spec patch. `kouneli-types`, `kouneli-core`, `kouneli-mode` and `kouneli-node` merge after an adversarial review, by the human. Ithrane then re-pins (as item 15) and moves its bindings to announces.

## Consequences

- A validator's binding reaches every node that hears its announce, including nodes that have never linked to it, at no cost beyond the announce it already sends.
- Applications get a second use of announces without touching Kouneli mode's field or the wire format.
- **What it doesn't do:** discovery for a node that hears no announces. That still needs bootstrap addresses and Ithrane's own exchange. An attacker controlling a newcomer's only relays can still withhold announces (Ithrane's proposal §4).
