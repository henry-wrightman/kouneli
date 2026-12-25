# Using Kouneli in an application

How an application such as Ithrane runs an Kouneli node and uses spec §12's API. The spec is the contract: where this guide and the spec differ, the spec is right and this guide is a bug. [`crates/kouneli-runner/examples/two_nodes.rs`](../crates/kouneli-runner/examples/two_nodes.rs) starts two nodes, connects them, and sends with and without a hold. Its test runs it, so it keeps up with the API:

```sh
cargo run -p kouneli-runner --example two_nodes
```

## Depending on Kouneli

Kouneli isn't on crates.io. Pin it as a git dependency, by a release's tag or by commit, and read [`api-changelog.md`](api-changelog.md) before you move the pin. The crates an application uses:

| Crate | For |
| --- | --- |
| `kouneli-core` | The `Network` trait, `Inbound` and `InboundMessage`, `InboundConfig`, `group_id`, and the types it re-exports from `kouneli-types`, such as `Destination`, `IdentityHash`, `Aspect`, `Priority`, `SendOptions`, `SendReceipt`, `Delivery`, `SendError` and the group types |
| `kouneli-runner` | `Node`, which runs the node on your Tokio runtime; `NodeThread`, which runs it on a thread of its own; the keys file (module `keys`) and the emission-time file (module `emission`) |
| `kouneli-iface` | Interface settings such as `TcpConfig`, and interfaces you open yourself, such as `open_udp` |
| `kouneli-wire` | Only to work out a node's destination from its identity (see Addresses) |

No backend or runtime type appears in §12's API, so code that holds a `Network` doesn't depend on `kouneli-runner`, and a test double can implement `Network` in its place. Its async methods return `impl Future`, so code is generic over `N: Network` rather than holding a `dyn Network`. The trait has no default methods, so a method added in a later commit breaks such doubles; the changelog says when.

## Starting a node

A node needs three things: an identity, a place to keep announce times, and limits for its inbound streams.

- **A data directory.** It must belong to the user the node runs as, and nobody else may write to it. `keys::load_or_create(dir)` reads the identity from the `keys` file there, or creates one on first use. It refuses a file that others can read, a symlink, or a file of the wrong size, and never replaces one (D10). Back the file up if the identity must outlive the machine.
- **`EmissionStore::open(dir)`** keeps the time of the node's last announce in `emission-time` in the same directory, so announces stay newer than the last one after a restart, even with the clock behind (D58).
- **`InboundConfig`** sizes the streams: messages per stream, overrides per aspect, and bytes across all of them. `InboundConfig::default()` is the most allowed: 256 messages per stream and 8 MiB in all. A node may lower these but never raise them.

Then call `Node::start_with(keys, inbound, options, store)` inside a Tokio runtime, which must keep running while the node does. If your program has no Tokio runtime, use `NodeThread::start` with the same arguments. §12's futures (`send`, `delivered`, `recv` and the rest) need no particular runtime, so you can await them from any executor. `Node::listen` and `Node::dial` do need the node's Tokio runtime.

`NodeOptions::default()` is right for most applications:

- **`transport(false)`:** the node doesn't relay for others. Turn relaying on for a node that should carry others' traffic. You can switch it while the node runs with `Node::set_transport`, for instance only while a phone charges (D73).
- **`prove_deliveries(true)`:** the node signs a delivery proof for each single packet it hands to a stream. The proof is what moves the sender's receipt to `Delivered`, and held sends depend on it. Turning it off saves a signature and about 83 bytes back per message, which matters on LoRa.
- **`proof_wait(10 s)`:** how long a sender waits for a proof before the receipt is `Unconfirmed`. It counts from when the packet leaves the queue, or, on a LoRa radio with air timing, from when the radio reports the node's frames there last ended (D97). On a busy LoRa channel proofs can come later than that (D85), so a longer wait avoids receipts that say `Unconfirmed` for messages that arrived.
- **`open_links(true)`:** the first send to a destination also opens a link, and later sends use it, settled by its acknowledgements. Off, every message is a single packet, settled only by the recipient's proof, so turn it off only where recipients prove deliveries; `link_quality` then reports nothing. Consider turning it off on LoRa: in the simulator's committee tests (D85, provisional until real radios are measured), a group send to 21 members took nearly three times the transmissions and over twice the airtime with links.
- **`kouneli_mode(false)`:** on, the node offers Kouneli mode's *groups*. It exchanges keys with the members of each group you define whose nodes offer them too, and sends a group to the members a LoRa radio reaches as one packet, with copies for the rest (ADR 0016). `send_group` and its receipt are the same either way. See `docs/api-changelog.md` before turning it on: keys take time, the proof wait must allow for copies, and members can prove only so many packets an hour (D95).

Some caveats:

- The keys and emission-time files are Unix-only for now. On Android, see Kotlin below.
- The startup errors (`KeysError`, `EmissionError`, and `NodeError` from `kouneli-node`) implement `std::error::Error`, so `?` converts them into `Box<dyn Error>`, and each prints a message saying what's wrong. `NodeThread::start` returns an `io::Error` instead, of kind `InvalidInput` and wrapping the `NodeError`, which `get_ref` and `downcast_ref` recover.

## Connecting

A node with no interfaces reaches nobody. Each interface is one TCP connection, one UDP socket or one Bluetooth connection.

- **TCP:** `node.listen(addr, TcpConfig::default())` accepts connections and returns the address it bound. `node.dial(addr, TcpConfig::default())` connects, and connects again whenever the connection drops, waiting longer each time, up to a minute.
- **UDP broadcast on a LAN:** `open_udp(node.interface_id(), bind, broadcast).await?` opens one, and `node.add_interface(interface)` hands it to the node.
- **Bluetooth LE:** phone to phone, through the Android library (ADR 0007).
- **LoRa:** not yet. `kounelid` can find and configure an RNode, but keeps its radio off until a real device has been checked (ADR 0005), so nothing is sent over LoRa.

**Listen only where you trust everyone who can connect.** Anyone who reaches a listener joins the network, unless it takes an interface access code. An application can set one on TCP and UDP (`TcpConfig::access`, `open_udp_with`; D132), but the scheme may change (ADR 0019), and `kounelid` has no flag for it yet. Don't listen on a public address.

A node announces each of its destinations when an interface opens, and every 10 minutes after.

## Addresses

An application names what it listens on with an aspect, such as `ithrane.zone`. The format:

- an application name, then optional parts, joined by dots (spec §5);
- each part uses only ASCII letters, digits, `_` and `-`, which is Kouneli's own rule, stricter than the reference;
- at most 128 bytes in all.

`Aspect::new` rejects a malformed name at once. A misspelt but valid name, such as `ithrane.zoen`, is accepted, and nobody listens on it.

A destination is 16 bytes, derived from the aspect and a node's identity, so it is the same wherever that node is. Subscribing to an aspect starts the node accepting and announcing its destination for it. `Node::register` does the same and returns the destination, so you can share it:

```rust
let inbox = node.network().subscribe(&aspect);
let mine = node.register(&aspect); // the address to give others
```

Kouneli has no directory. Applications learn each other's destinations out of band, such as from a zone's membership list, and carry them as bytes (`Destination::from_bytes` and `as_bytes`). A node's identity hash is enough: `kouneli_wire::destination_hash(&NameHash::of(&aspect), &identity)` is its destination for `aspect`. Code that holds only a `Network` gets its own the same way, from `local_identity()`.

A destination is reachable once its node's announce has arrived over an interface that is still open. `Node::knows_path` says whether it has.

## Sending

```rust
let receipt = network.send(&to, Priority::Payment, payload).await?;
```

- **Size:** `max_payload(&to)` is the largest payload, 382 bytes today. A larger one fails with `PayloadTooLarge`. Kouneli never splits a payload silently: send a larger one with `send_transfer`.
- **Size on LoRa:** losses rise sharply above about 124 bytes per frame (spec §11). That counts the whole frame, and encryption adds about 100 bytes to a single packet, so only payloads of a few bytes fit. Kouneli doesn't report each interface's single-frame payload yet.
- **Classes:** `consensus`, `payment`, `sync` and `bulk`, from highest to lowest. They share each interface under sustained load by weight, 8 : 4 : 2 : 1, so lower classes still move (D70). Pick the class by how much it matters that the message goes first, not by its size.
  - `control` is above them all, always sent first and uncapped. It's for the node's own link traffic, so applications shouldn't use it.
  - `bulk` also carries the node's delivery proofs and packets it forwards for others.
- **Links:** the first single packet to a destination also opens an encrypted link to it, and later sends go over that link while it is open. This is internal: the API is the same either way.

`SendError` is `#[non_exhaustive]`, so a match needs a catch-all:

| Error | What to do |
| --- | --- |
| `PayloadTooLarge { max }` | Send less. Retrying the same payload never helps. |
| `NoPath` | No announce from the destination has arrived yet, or the interface its path came by has closed. The refusal asks the network for a path (D44), so a retry soon may succeed. Or send with a hold. |
| `QueueFull { class }` | This class's outbound queue is full: 256 frames, of which one interface may hold at most 192 when several are open. Back off; the queue drains as the interface sends. |
| `RateLimited` | Back off (spec §13). |
| `NotPermitted` | The path's interface may not carry encrypted traffic, as on amateur-radio bands, and everything Kouneli sends to a destination is encrypted (D65). Retrying won't help until the path changes. |
| `Closed` | The node is stopping. Stop sending. |
| `Unsupported` | This node doesn't offer the operation. Retrying won't help. |
| `UnknownGroup` | The group isn't defined on this node. Define it first. |
| `HoldFull` | Too many held messages, for this destination or in all. Retry later. |

## Receipts

A successful send returns a `SendReceipt`. It starts `Pending` and changes once, to `Delivered` or `Unconfirmed`. Read it with `delivery()`, or wait with `delivered().await`.

- **`Delivered`:** the destination's node took the message for its application, by a signed proof or the link's acknowledgement. It doesn't mean the application read it. Nor does it mean the message is still queued: later messages may displace it from a full stream before the application reads it. And a message sent over a link is acknowledged even if a full stream drops it as it arrives, or nobody subscribes to the aspect. That covers held sends and a group send's copies whenever a link to the recipient is open. Single packets, LoRa group packets and transfers aren't reported `Delivered` then (D61, D138).
- **`Unconfirmed`:** no answer is coming. The wait ran out, the link closed, or the node stopped. It also comes when a frame never left the queue within 60 seconds, or when more than 1,024 receipts are waiting and this one is the oldest. The message may still have arrived, so an application that resends must cope with duplicates.

A recipient that doesn't prove deliveries leaves single packets' receipts `Unconfirmed`, even when they arrived.

## Transfers

```rust
let receipt = network
    .send_transfer(&to, Priority::Sync, snapshot, Urgency::Normal)
    .await?;
```

A transfer carries up to 8 MiB less one byte (`TRANSFER_PAYLOAD_MAX`) over the link the node opens to the destination, and the destination's stream receives it whole, in its class, as one message (spec §12, D137).

- **Order:** transfers to one destination go one at a time, in the order sent. Messages to it still go meanwhile.
- **Limits:** a node holds at most 4 transfers or 8 MiB per destination, and 32, or 32 MiB, in all, waiting or in progress. Past them the call returns `QueueFull`.
- **Where it may go:** it needs a link, so a node with links turned off returns `NotPermitted`. An interface under 1 Mbit/s, such as LoRa, carries only transfers marked `Urgency::Necessary`; others return `NotPermitted`, also when the link already open to the destination is on such an interface.
- **Receipt:** `Delivered` once the destination's node has the whole payload, has checked its hash and has queued it for the application. `Unconfirmed` if the destination refused it (its own limits, 8 MiB per sender and 32 MiB in all, or no room in its stream), the link closed, no answer came within 2 minutes of the last chunk, it took longer than 2 minutes plus its size at 512 bytes a second, or the node stopped.
- **Sharing the receiver:** a receiver shares its room fairly between the links sending to it. When it's full, a new transfer within its link's share can drop one from a link holding more than its share, and that transfer's receipt reads `Unconfirmed`. A link sending one transfer of no more than 328 KiB at a time, as Kouneli does, is always within its share (D146).
- **Messages beside a transfer:** a transfer leaves room on its link for messages to the same destination, so they still go first in their class (D146).
- **Speed:** on interfaces of 1 Mbit/s or more, a receiver lets the sender have up to 64 messages in flight on a link carrying a transfer, and the sender works up to that as acknowledgements come. One 4 MiB transfer between two nodes measured about 340–380 KiB/s on loopback and 210 KiB/s at a 100 ms round trip (D147). Slower interfaces keep 8.
- **Room at the receiver:** a transfer counts against the receiver's inbound byte total like any message, so a busy receiver may drop a large one after it has all arrived. It then refuses the transfer, and the receipt reads `Unconfirmed` (D138).
- **Nothing is resumed:** a dropped transfer starts again only when the application sends it again. Transfers take no hold and aren't kept across restarts.

## Held sends

```rust
let hold = SendOptions::new().hold(Duration::from_secs(3600));
let receipt = network.send_with(&to, Priority::Sync, payload, &hold).await?;
```

A held send never returns `NoPath`. It fails only with `PayloadTooLarge`, `HoldFull` or `Closed`, and any error from trying it is kept inside the hold. Here is what happens to it (spec §12, ADR 0012):

1. The node tries it at once if it knows a path. If not, it asks for one, and asks again at most every 5 minutes.
2. Each newer announce from the recipient releases up to 4 of its held messages, oldest first. Announces come when an interface opens and every 10 minutes after.
3. Attempts are spaced at least one proof wait apart, doubling up to an hour. If an attempt goes unsettled, the next usually waits for the next announce, about 10 minutes.
4. It stops when the recipient settles an attempt, when the hold ends (7 days at most), or after 16 attempts.

- **Settling:** the link's acknowledgement settles an attempt, and so does the recipient's proof. A recipient that doesn't prove deliveries never settles a single packet. It gets up to 16 copies, and the receipt ends `Unconfirmed`. Turn proofs on at nodes that receive held sends. A recipient whose stream is full doesn't prove an attempt it drops, so the message is tried again; over an open link the attempt is acknowledged all the same, and the hold ends `Delivered`.
- **Duplicates:** a held message may arrive more than once, since a proof can be lost after its message arrived. Make held messages safe to apply twice, for example by carrying an id.
- **Restarts:** held messages aren't kept across a restart of the sending node.
- **Limits:** 32 held per destination and 512 in all. Past either, the send returns `HoldFull`.

## Groups

```rust
let group = network.define_group(&members)?;
let receipt = network.send_group(&group, Priority::Consensus, payload).await?;
```

A group is a fixed list of destinations, such as an Ithrane zone's validators.

- **Its id** depends only on its distinct members, so every node that defines the same list gets the same id (`kouneli_core::group_id`). A changed list is a new group.
- **`define_group`** fails with a `GroupError`: `Empty`, `TooManyMembers` (over 64), `TooManyGroups` (16 already held) or `Closed`.
- **`send_group`** sends one copy to each member, skipping this node's own destinations, as a plain `send` with no hold. A member with no path is `NoPath` in the receipt, and nothing tries it later. Hold a send to each member yourself if they must get it.
- **Failures:** one member's failure doesn't stop the others. The whole send fails only if the node is closed, the group isn't defined on this node, or the payload is over the smallest `max_payload` among the members.
- **The receipt** lists each member tried with its own result (`members()`), counts them (`delivery()`), and waits for them all (`delivered().await`).
- **`forget_group`** drops the group for every caller on the node. Receipts already returned stay valid.

## Receiving

`subscribe(&aspect)` returns the aspect's `Inbound` stream. `recv().await` waits for the next message, and `try_recv()` never waits. Each `InboundMessage` has `from`, `class` and `payload`.

- **`from` is always `None` for now.** Single packets are anonymous (D22), and links don't identify their initiator yet. An application that needs to know the sender signs its payloads.
- **`class` is whatever the sender claimed** (D9). Don't trust it for anything but ordering.
- **Order:** a stream yields higher classes first, and within a class the order messages arrived at this node. Nothing else is promised: not the order a sender sent in, and not the order across senders.
- **Full streams drop.** When a stream is full, the lowest class present loses its oldest message, and a lower class never displaces a higher one. `dropped()` counts the drops, and `len()` is what's queued. Read promptly.
- **Keep the `Inbound`.** Every handle to one aspect shares one queue, so a second `subscribe` gives you a second reader of the same messages, not a copy of them. The stream ends when its last handle is dropped. After that, messages to the aspect are discarded, and link messages are still acknowledged.

## Announce data

`set_announce_data(&aspect, data)` puts up to 256 bytes in the announces of your destination for `aspect`, so nodes that hear them learn something before they ever reach you (ADR 0018). Ithrane puts a validator's signed binding there.

- **Set it before `subscribe`** when you have it at start: the data then goes in the destination's first announce. A change after that goes out at once on every interface, within the node's pace: 5 fresh announces at once, then one a minute, shared by every announce the node signs. Several changes to one destination while it waits go out as one announce, and path-request answers carry the old data until then. Peers reconnecting often spend the same pace, so a change can still take up to the next periodic announce, 10 minutes. Empty data clears it the same way.
- **It is public and signed only by your node's identity.** Anyone can copy it into an announce of their own, so readers check that it names the identity that announced it. Make it self-delimiting: a reader may find bytes after it.
- **Refused, never cut short:** more than 256 bytes, data opening with `0x00 a m i` (Kouneli mode's field), the aspect `ami.node`, and data for more than 16 aspects at once.
- **It isn't kept across restarts.** Set it again after starting.

`announces(&aspect)` gives the announces other nodes make for `aspect`, as `HeardAnnounce`s: the destination, the identity that signed it, its emission time and its data, with Kouneli mode's field stripped. Opening it registers no destination of yours.

- **Each comes once:** only an announce later than the last delivered for its destination, so copies and replays don't come twice once you have taken it. One dropped before you took it may come again. A newer one replaces one still waiting. Over 4,096 destinations the node forgets the oldest, and an older announce of a forgotten one may come again.
- **Check the data yourself.** Kouneli checked only that the identity's key signed it. Check that it names that identity and destination, and any signature of your own inside it. A reference sender's stamp may follow it, and a sender that uses ratchets puts 32 bytes of ratchet in front of it, so the data is yours only once your own layout checks out.
- **Drain it promptly.** It holds 256, dropping the oldest when full (`dropped()` counts them), and a flood of announces can push out the one you wanted. A node has at most 16 announce streams; handles to one aspect share one, and it ends when the last is dropped.
- **Order** is the order they arrived. Order by `emission_time`, which increases per identity for nodes in Kouneli mode, or by your own data.

## Shutting down

`Node::shutdown` closes the node:

- sends return `Closed`;
- held messages end `Unconfirmed`;
- streams yield what they hold, then `None`;
- every interface closes.

Dropping the `Node` does the same, once its driver task next runs. Dropping a `NodeThread` also waits for its thread to end. A `NetworkHandle` doesn't keep the node running: once the node is gone, its sends return `Closed`.

## Kotlin and Android

`kouneli-ffi` gives Kotlin the same API through UniFFI (ADR 0006). There's no published artifact yet. `just android-library` writes the Kotlin and builds the library into `android/kouneli/build/outputs/aar`. The native libraries go inside once `just android` has built them.

- **Starting:** `KouneliNode.start(context)`, from the Android library, keeps the keys in the app's no-backup directory (ADR 0009). That storage can't be read until the user has unlocked the phone since it booted. Call it only after that, not in Direct Boot, or it fails. Elsewhere, use `KouneliNode.start(dataDir, KouneliOptions())`.
- **The node:** `register`, `listen`, `dial`, `openUdp`, `setRelaying`, `knowsPath`, `status` and `shutdown`. For Bluetooth, `kouneli.android.bluetooth.KouneliBluetooth(context, node).start()` advertises, scans and connects, and calls `openBluetooth` for you.
- **The API:** `network()` gives an `KouneliNetwork`. It has suspending `send`, `sendWith` and `sendGroup`, plus `localIdentity`, `maxPayload`, `defineGroup`, `forgetGroup`, `subscribe`, `setAnnounceData`, `announces` and `linkQuality`.
- **Types:** destinations, identities and group ids are 16-byte arrays, and the wrong length is an error. Errors are `KouneliSendError` for sends, `KouneliAnnounceDataError` for announce data and streams, and `KouneliError` otherwise. Kotlin names them `…Exception`.
- **No callbacks into Kotlin:** Kotlin pulls, with `recv()` on a stream and `delivered()` on a receipt.
- **Stopping:** call `shutdown()` on the node. Then `close()` it, along with its networks, streams and receipts, or use `use { }`. Don't rely on garbage collection: UniFFI frees the native side on `close()`, and the node runs until its last reference is freed.

`android/vectors` runs the shared vectors through these bindings, which makes it a working example of most calls.

## Testing an application

- **The vectors.** `spec/vectors/api/` describes the API's behaviour in TOML, independent of any backend, and [`spec/vectors/README.md`](../spec/vectors/README.md) defines the format. Run them against whatever your application uses as a `Network`, including its own simulator or test double, so that it behaves as Kouneli does. `kouneli-vectors` reads them and runs them against a `Harness` you write over your `Network`; add it to your dev-dependencies, pinned by git as the other crates are, and see `crates/kouneli-runner/tests/api_vectors.rs` (D142). `android/vectors` is a runner in Kotlin.
- **A test double.** Implement `Network` yourself:
  - `SendReceipt::tracked()` gives a receipt and the resolver that settles it;
  - `SendReceipt::accepted()` gives one that is already `Unconfirmed`;
  - `kouneli_core::Inboxes` gives the streams: `Inboxes::new(config)`, `stream(destination, &aspect)` for `subscribe`, and `deliver` to put messages in them.
- **The simulator.** `kouneli-sim` is a deterministic backend with simulated links, LoRa among them. It is what Kouneli's own tests use, and an application can use it as a dev-dependency.
- **Real nodes.** Several `Node`s in one process over loopback TCP, as in the example, test the real stack in well under a second.
