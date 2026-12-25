# Kouneli specification (draft 0.1)

Kouneli (κουνέλι, "rabbit") is a network layer that works the same over any link. Nodes are named by cryptographic keys, not by IP addresses, so the same identity, addressing and delivery rules hold over LoRa radio, local Wi-Fi, the internet or any future link. Ithrane, the ledger, is Kouneli's first user, but Kouneli knows nothing about ledgers.

Status: draft for Phase 0. Values marked *provisional* must be confirmed by measurement before the phase that depends on them. MUST and MUST NOT are binding and enforced by the harness where possible.

## 1. Goals and non-goals

**Goals**

1. One identity and address for a node on every link type.
2. Delivery that degrades gracefully: when fast links disappear, slower links keep carrying the same messages, only with less capacity.
3. Store-and-forward delivery to nodes that are offline or out of range.
4. A small, stable API that applications such as Ithrane depend on, with internals that can be replaced.
5. A wire format of its own, which starts from Reticulum's as of `rns` 1.6.0. Working with Reticulum's network or applications is not a goal (ADR 0019).
6. Runs on Linux, Android, iOS and in browsers (through a gateway), from one Rust core.

**Non-goals**

- Ledgers, consensus, payments or any application logic.
- Anonymity guarantees comparable to Tor. Kouneli encrypts content, but traffic analysis on radio links is out of scope for v0.
- Replacing IP on the internet. Kouneli runs over IP where IP exists.

## 2. Design principles

1. **Fail closed.** Malformed, oversized or unauthenticated input is dropped before it uses memory or CPU.
2. **Bound everything.** Every queue, cache, table and retry has a stated limit.
3. **Respect the link.** Each interface has a bandwidth and airtime budget, and Kouneli MUST stay within legal radio limits.
4. **No trusted clocks.** Local time is used only for timeouts and expiry hints, never for security decisions.
5. **One implementation of each rule.** Parsing, crypto and routing logic live in the Rust core, never duplicated per platform.
6. **Replaceable internals.** Applications see only the public API in section 12.

## 3. Architecture

```
          applications (Ithrane, messaging, tools)
                         │
                 ami public API (§12)
                         │
   ┌─────────────────────┴─────────────────────┐
   │ kouneli-core: identity, packets, routing,     │
   │ links, delivery, priority, limits         │
   └─────────────────────┬─────────────────────┘
          backend trait (internal, replaceable)
     ┌──────────────┬────┴─────────┬─────────────┐
     │ reticulum    │ native       │ simulator   │
     │ compat (Kouneli's│ (extensions, │ (tests,     │
     │ own code)    │ later)       │ link models)│
     └──────────────┴──────────────┴─────────────┘
          interfaces: TCP, UDP, LoRa (RNode), …
```

**Crates** (provisional names and line budgets; raising a budget needs human approval)

| Crate | Responsibility | May depend on | Line budget |
| --- | --- | --- | --- |
| `kouneli-types` | Identity hashes, destinations, priority classes, limits, errors | none | 1,500 |
| `kouneli-crypto` | Wrappers over reviewed crypto libraries | types | 1,400 |
| `kouneli-wire` | Packet encoding, strict parsing, packet hashes, announce signing and verification for each mode, and interface access codes | types, crypto | 3,000 |
| `kouneli-route` | Announces, path tables, bandwidth budgets | types, wire | 6,000 |
| `kouneli-link` | Encrypted sessions, delivery | types, crypto, wire | 7,000 |
| `kouneli-radio` | Radio rules with no I/O: each region's limits, airtime, the transmit gate and station identification (§7) | types, wire | 2,500 |
| `kouneli-iface` | Interface drivers: TCP, UDP, RNode serial or Bluetooth, KISS TNCs | types, wire, radio | 11,500 |
| `kouneli-transfer` | Chunked transfer: splitting, reassembly and its limits | types, crypto | 2,000 |
| `kouneli-delivery` | What becomes of a sent message: single packets awaiting proofs, messages awaiting a link's acknowledgement, duplicate suppression, and messages held for a recipient (ADR 0012) | types, crypto, wire, route, link | 2,000 |
| `kouneli-mode` | Kouneli mode (§11): the capability field in announces, `ami.node`'s messages, and the keys group delivery's stage 2 uses (ADR 0013, ADR 0016) | types, crypto, wire | 4,500 |
| `kouneli-core` | Public API, wiring, backend trait, groups | all of the above | 3,500 |
| `kouneli-node` | The Reticulum-compatible backend: a node engine with no I/O that wires routing, links, transfers and identity | types, crypto, wire, route, link, transfer, delivery, mode, core | 17,000 |
| `kouneli-sim` | Deterministic link simulator and simulator backend, dev-only | all | 8,000 |
| `kouneli-ffi` | UniFFI bindings (Kotlin, Swift); the browser's come with their own crate (ADR 0014) | core, iface, runner | 1,800 |
| `kouneli-runner` | Runs a node on Tokio over real interfaces: the driver, connections, the keys and emission-time files, the handle applications link in-process, and a node on a thread of its own for the bindings | core, iface, node | 6,500 |
| `kouneli-ws` | The browser gateway's WebSocket listener and connections, on Tokio (ADR 0014) | types, crypto, wire, iface | 3,000 |
| `kouneli-wasm` | The browser node: the engine's driver on the page's event loop, its WebSocket, timers, keys and emission time in browser storage, and the §12 API for Rust (ADR 0014) | types, crypto, wire, core, node | 2,600 |
| `kouneli-js` | The browser node's JavaScript bindings, through `wasm-bindgen`: §12 with promises (ADR 0014, D140) | types, core, wasm | 1,500 |
| `kouneli-vectors` | The §12 API vectors: their model, parser and one runner for every backend's tests, and the browser's through a gateway; dev-only (D142) | core, wasm | 1,800 |
| `kounelid` | Daemon and command-line interface: flags, the control socket and the browser gateway | core, iface, node, runner, ws | 7,500 |

## 4. Compatibility and backends

Kouneli implements a wire protocol whose packets, announces, links and single-packet delivery match Reticulum's as of `rns` 1.6.0, behind a stable API. It doesn't follow later Reticulum releases (ADR 0019). "Compatibility mode" in this document means that format. Its internals stay replaceable, and it has its own extensions (§11). Kouneli does not use Reticulum-rs as a backend or dependency (ADR 0002).

| Phase | Backend | Purpose |
| --- | --- | --- |
| 1+ | `reticulum` backend: Kouneli's own implementation of Reticulum's wire protocol | A proven format, tested against an independent implementation |
| Later, if needed | `native` mode with Kouneli's own extensions | Only where an application needs something the format can't carry. The first change that breaks compatibility with `rns` 1.6.0 also says how nodes tell the formats apart |

Rules:

- The backend MUST sit behind an internal trait. No backend type appears in the public API.
- Compatibility mode is pinned to `rns` 1.6.0 and tested against it, as a check of Kouneli's code. The pin doesn't move (ADR 0004, ADR 0019).
- Kouneli MUST NOT copy code or documentation text from the reference Reticulum implementation, whose license adds clauses beyond standard open source. Reimplement from observed behavior and public descriptions, and get the license question reviewed before the first release is published, unless the human decides in D143 to publish without it. The reference's source MUST NOT be read for Kouneli's work (ADR 0019).
- Reticulum-rs describes itself as a port of the reference implementation, so it is treated as possibly derived from it. Kouneli MUST NOT copy or adapt its code or documentation text unless the license review allows it. Kouneli MAY run it as a separate program to observe behavior, for example as an extra interop peer, but MUST NOT add it as a Cargo dependency.

## 5. Identity and addressing

The key types and hash sizes below match the pinned reference's public descriptions (ADR 0004). The exact inputs to each hash MUST be confirmed against the reference before implementation.

- An identity is an X25519 key pair for encryption plus an Ed25519 key pair for signing.
- A destination address is a 16-byte truncated hash of the identity and an application name with aspects, for example `ithrane.zone.<zone_id>`.
- Addresses don't encode location, so a node keeps its address when it moves between links.
- Identity keys are generated on the device and never leave it. Backup and recovery are the application's responsibility.

## 6. Packets

In compatibility mode, packets follow Reticulum's format: a flags byte (interface access code flag, header type, context flag, propagation type, destination type, packet type), a hop count, an optional interface access code, an optional 16-byte transport ID, the 16-byte destination, a context byte and the payload. Maximum packet size is 500 bytes. The largest payload is 464 bytes in a plain packet and 383 bytes in an encrypted single packet (ADR 0004). The payload of a link packet is about 415 bytes (*verify*).

An interface may have an access code (ADR 0017). What follows is the scheme built for TCP and UDP, which matches `rns` 1.6.0's (ADR 0004). It needn't stay so: a design of Kouneli's own is decided before other interfaces take codes (ADR 0019). Its keys come from the interface's network name, passphrase or both. On such an interface every packet goes out with the access code flag set, a code of 1 to 64 bytes after the hop count, and every other byte masked. The code is the end of an Ed25519 signature over the packet as it would be sent without one, and its length is the interface's setting. The code isn't counted in the 500 bytes, so a frame may be longer by the code's length. The receiver removes the code and unmasks the packet before parsing it, and a relay adds the outgoing interface's own code, or none.

Parsing rules:

- Reject packets above the interface's maximum before allocating.
- Reject unknown flag combinations and trailing bytes.
- Every parser has a fuzz target and a property test that re-encoding a parsed packet gives the same bytes.
- Hashes and addresses are fixed-size byte arrays, never strings.

## 7. Interfaces

| Interface | Phase | Notes |
| --- | --- | --- |
| TCP | 1 | Internet and backhaul between known nodes |
| UDP (local broadcast) | 1 | Local Wi-Fi and Ethernet discovery |
| LoRa via RNode firmware | 1 | Over USB serial or Bluetooth from a phone |
| Bluetooth LE (phone to phone) | 2 | Short range, no radio hardware needed |
| Wi-Fi HaLow or long-range Wi-Fi | 2 | Validator backhaul for Ithrane zones |
| Serial and packet radio (KISS) | 3 | Existing radio gear, over serial or a software TNC's TCP port; licence-free bands first, amateur with identification (ADR 0015) |
| Browser gateway (WebSocket) | 3 | Browsers can't open raw sockets; a browser runs an Kouneli node and connects to a gateway node (ADR 0014) |
| Satellite | Later | Only through a gateway node |

TCP listeners and dialled connections and UDP interfaces may each have an access code (§6), 16 bytes long by default. RNode and KISS interfaces take one once Kouneli's own design is decided (ADR 0019). The browser gateway can't have one, since a code in a public page is public (D12), and Bluetooth LE links don't take one. On an interface configured for amateur use codes are refused, until the regulations review decides whether a masked packet obscures its meaning.

### The browser gateway

- Each WebSocket binary message carries one packet, at most the MTU. A text, fragmented or larger message closes the connection.
- The gateway's listener is off by default and binds only where configured. Kouneli doesn't terminate TLS; a web server in front of it does. The handshake's origin must be one the operator lists, or a loopback origin when none is listed; that protects visitors' browsers and authenticates no one.
- A gateway caps its connections, below the node's interface limit, and gives them one shared budget for signature checks and new paths, besides each interface's own limits. It pings every 30 s and closes a connection silent for 600 s.
- A node with a gateway listener relays; switching transport off closes the listener. It relays browsers' announces onto its IP interfaces, not its radio interfaces, and answers path requests for browsers.

### Radio limits

Kouneli MUST enforce these per interface, configured by region (values from research; *verify against current regulations*):

| Region and band | Limit |
| --- | --- |
| EU 868 MHz (most sub-bands) | 1% or 0.1% duty cycle |
| EU 869.4–869.65 MHz | 10% duty cycle at up to 500 mW |
| US 902–928 MHz, frequency hopping | 400 ms per channel in 20 s, at least 50 channels |
| US 902–928 MHz, 500 kHz digital modulation | No dwell limit |

Typical LoRa rates at 125 kHz run from about 5.5 kbps (SF7) to about 0.3 kbps (SF12). Meshtastic's LongFast preset is about 1.07 kbps. Applications MUST be designed for a few kilobits per second at best on LoRa.

Encryption is allowed on ISM bands. Amateur bands generally forbid it, so Kouneli MUST NOT enable encrypted traffic on an interface configured for amateur use.

An interface configured for amateur use MUST have the operator's callsign, and MUST identify its station with it before its first transmission, at an interval the operator sets, and when it stops after transmitting (*verify against current regulations*). Until radio interfaces can, `kounelid` refuses amateur use; the radio is off meanwhile (ADR 0015, D69).

## 8. Routing

- Nodes broadcast signed announcements of their destinations and public keys.
- `kouneli-wire` verifies each announcement before it reaches `kouneli-route`. The packet's destination field MUST equal the address derived (§5) from the public keys and name hash in the announcement, and the signature MUST be valid. The binding check runs first because it is cheaper.
- `kouneli-route` takes announcements only as a verified type that `kouneli-wire` constructs after both checks pass. `kouneli-wire` also signs the node's own announcements and exposes the packet hash of each parsed packet, so `kouneli-route` needs no crypto dependency.
- Link proofs and delivery proofs that a transport node relays are verified the same way before they change link-table or reverse-table state or are passed on.
- Before verification, announcements MUST pass a per-interface limit and a node-wide limit on signature verifications. Neither limit keeps state derived from the announcement's contents. A packet whose hash matches an announcement already verified MAY be dropped before verification. Per-identity and per-destination limits (§13) apply only after verification.
- Verification proves only that the key holder created the announcement. Hops and transport ID are unsigned.
- An announcement's 10-byte random part is 5 random bytes, then its emission time: Unix seconds as a 5-byte big-endian number. Both are signed. The pinned reference takes a new announcement for a destination only when its emission time is later than any it has seen for that destination (ADR 0004).
- A node's emission times for each destination MUST strictly increase, across restarts too. A node that offers Kouneli mode (§11) uses one sequence for all its destinations, so its times increase per identity. Each is the later of the node's clock in Unix seconds and one more than the last it used. Before the announcement is sent, a time no earlier than it is stored; a node may store one ahead, so it writes less often. A restarted node whose clock is behind the stored time, or isn't set, counts on from the stored time.
- An announcement whose emission time is not later than that of its destination's current path never replaces the path. A copy of the same announcement, with the same random part, may still shorten it (D21).
- Transport nodes keep path tables built from announcements, with hop limits (maximum 128) and expiry.
- Announcements use a capped share of each interface's bandwidth (Reticulum uses about 2%; *provisional*).
- Path tables, announce caches and pending-path requests are bounded, with eviction by age and priority.
- Unknown, malformed or unverified announcements are dropped and lower the score of the interface they arrived on.

## 9. Links and encryption

- A link is an encrypted session set up by a three-packet handshake with fresh ephemeral keys, giving forward secrecy.
- Content is encrypted and authenticated with Reticulum's token format: AES-256-CBC with PKCS7 padding and HMAC-SHA256, without Fernet's version and timestamp fields (ADR 0004). Kouneli checks the MAC in constant time before it decrypts anything.
- Kouneli uses only reviewed crypto libraries through `kouneli-crypto`, and implements no primitives itself.
- Secrets use zeroizing types and are never logged.

## 10. Delivery

| Mode | Use |
| --- | --- |
| Single packet to a destination | Small messages, such as an Ithrane spend or receipt |
| Link with acknowledgements | Reliable sessions between two nodes |
| Chunked transfer | Data larger than one packet, split and reassembled with integrity checks |
| Store-and-forward | Messages held until the recipient appears, with size and time limits: by the sender's node, and by store nodes if a later decision adds them (ADR 0012) |

Delivery receipts are signed by the recipient, so senders and applications can prove delivery.

## 11. Extensions (Kouneli mode, negotiated)

These are versioned and negotiated per peer. A peer that doesn't support them still interoperates in compatibility mode. Those that travel between nodes are Kouneli mode, carried in ordinary packets that reference relays carry; native mode (§4) isn't needed for them (ADR 0013):

- A node that offers Kouneli mode starts the app data of every announce it makes with 7 bytes: `0x00`, the ASCII bytes `ami`, a version byte and a 16-bit set of capabilities. A peer's capabilities are those in the newest announce from its identity, by emission time, the one heard last on a tie; an announce without the field means none. Within a version a bit's meaning never changes, unknown bits are ignored, and a higher version than the reader knows means none. The field ships with the first capability. It is 7 bytes in every version, so readers can find what follows it; a field of another length would take other leading bytes. An application's announce data (§12) follows it (ADR 0018).
- Kouneli-mode messages go to the peer's `ami.node` destination, named `ami` with the aspect `node` under its identity. It is announced every 6 hours, not when an interface opens, and in answer to a path request with a freshly signed announce. Each message starts with a version byte and a type byte; unknown ones are dropped and counted, and none reaches an application stream. A message that changes state proves its sender, on an identified link or with the sender's signature over contents that can't be replayed.

- **Priority classes:** `control`, `consensus`, `payment`, `sync`, `bulk`, from highest to lowest. `control` is always sent first. Under sustained load, the other classes share each interface's sending by weight, 8, 4, 2 and 1 from `consensus` down, so higher classes send most and lower classes still move; a class with nothing waiting leaves its share to the others.
- **Group delivery:** efficient delivery to a fixed membership list, such as an Ithrane zone's validators, without flooding the whole mesh. Each member's application defines the list, and it never leaves the node (ADR 0011, ADR 0016).
  - **One copy per member** over ordinary single packets is the base, and needs no negotiation.
  - **One transmission to the members in range** is the `groups` capability, bit 0 of Kouneli mode's version 1. A sender sends one group packet on the LoRa interface where it *expects* the most members, when that is at least two and at most 63. The interface must allow encryption, and its driver must give the node its LoRa timing (D90).
    - **A member is expected** when it has a direct path on that interface, its node offers the capability, and it has accepted the key the sender's packets go under now: the current key, or during a rotation the previous one (D93).
    - **A node with several destinations in the group** is expected once, under its lowest-ranked one. Its others get copies too, so they get the message twice.
    - **Every other member gets a copy,** sent first. So do the expected members if the packet can't be made or queued.
    - **One group packet waits on an interface at a time.** While one does, no member is expected there, and those members get copies.
  - **Keys.** Each sender has its own key per group, at most a current and a previous one, and gives it to each capable member over `ami.node` in a key message. The message carries the sender's emission counter when it made the key, and a sequence that increases with every key message the sender sends.
    - **A member accepts a key** only for a group its own application defined, only from the identity behind one of that group's member destinations, only when it is the recipient, and never one older than a key it holds.
    - **It answers with a signed key-accepted message** that echoes the sequence, whatever its node does about proving single packets. It answers a key it already holds only under a higher sequence than any it answered, so a recorded key message can't make it transmit.
    - **The sender counts only the echo of the last sequence it sent** that member, so a recorded acceptance can't be replayed.
  - **Key messages spread out at random,** so members that key a group together don't transmit together (*provisional*):
    - a group's first key within 10 minutes;
    - a rotated key within 2 hours;
    - a resend an hour after the last send, plus up to 10 minutes, for a day at most.

    A node asks for a path to a member it can't reach, or to that member's `ami.node`. Signature checks on these messages come from the proofs' per-interface and node-wide budgets (§8). A message spends one only once its fields show it is meant for this node.
  - **The group packet** has destination type *group*, the group's id as its address, and is never forwarded. Inside a token encrypted with the sender's key it carries:
    - a per-key counter;
    - the map of expected members;
    - the reply slot length;
    - the class;
    - the message, no longer than a single packet's, so a copy can carry it.

    A member handles it in three steps:
    - **It takes the packet only directly:** no hops, no transport ID, context 0, on an interface it has LoRa timing for that allows encryption.
    - **It opens it** by trying the keys it holds for the group, at most a current and a previous one from each sender.
      - Each MAC check spends one of the arrival interface's inbound budget (§13).
      - A copy of a packet it already opened spends none.
      - It refuses contents with no member expected, a slot of zero or an unknown class.
    - **It keeps a replay window of 64 counters for each key.** A packet opens only through the window of the key that opened it, so a member delivers it at most once under one key and counter. It delivers only when the bit of one of its destinations is set, and then to each of its destinations in the group.
  - **Proofs in slots.** Each expected member proves the packet, as a single packet is proven, and adds its rank: how many expected members come before its lowest-ranked destination in the map.
    - **When it proves:** in the slot of that rank after it heard the packet end, listening first. It drops a proof whose slot has passed.
    - **Only plausible slots:** it proves only when the slot length is plausible for its own interface, from its own proof's airtime plus its radio's turnaround to four times that, each rounded up to whole milliseconds (D90).
    - **The slot length** is the proof's airtime, the radio's turnaround and a 20 ms guard (*provisional*, D90), in whole milliseconds up to 65,535.
    - **The sender's silence:** it hands out nothing on that interface from handing the packet to its driver until the packet's deadline, or, if the driver never reports it, until a queue wait (60 s) after the handover.
    - **The deadline:** the packet's end as its driver reports it, no later than a queue wait after the handover. Then a slot per expected member, one more slot, and the access rule's longest backoff (D93).
    - **Checking a proof:** a group proof addressed to the packet waiting on its arrival interface spends one of that interface's inbound budget, then, if admitted, a check from the proofs' signature budgets (§8). Only then is it checked against the identity of the member with its rank.
    - **At the deadline,** each expected member not proven gets a copy, whose proof settles its receipt. It is also marked missed: it isn't expected again until it accepts the key again.
    - **A packet never reported:** if its driver doesn't report it as sent within the queue wait, every expected member gets a copy, and none is marked missed.
    - **Ending a wait early:** an interface closing, the node stopping or Kouneli mode turning off ends it, and its receipts are unconfirmed.
    - **The proof budget:** a member's group proofs on an interface, from every sender together, draw on a bucket.
      - **Its size:** a quarter of the interface's hourly airtime allowance, or 9 s where the region sets none (*provisional*, D92).
      - **How it fills:** it starts full and refills at that much an hour. So proofs average at most that an hour, and spend at most twice it in any one hour.
      - **Past it:** a member doesn't send a proof the bucket can't pay for, and the sender's copy follows. The radio's own airtime limit (§7) still holds over everything it sends.
  - **Layouts.** Both key messages follow Kouneli mode's 2-byte header, version 1. Numbers are big-endian, and a message of any other length is refused. A public key is 64 bytes: the X25519 key, then the Ed25519 key. Each signature is Ed25519 over an ASCII domain string, then every field after the header and before the signature, with the key itself replaced by its SHA-256 hash.
    - **Key message,** type 1, 260 bytes in all:
      - group id (16);
      - key id (8);
      - key (64);
      - recipient's identity hash (16);
      - emission counter (8);
      - sequence (8);
      - sender's public key (64);
      - the name hash of the sender's member destination (10);
      - signature (64) over `ami.group.key`.
    - **Key accepted,** type 2, 188 bytes in all:
      - group id (16);
      - key id (8);
      - the sequence it answers (8);
      - the identity hash of the key's sender (16);
      - member's public key (64);
      - the name hash of the member's destination (10);
      - signature (64) over `ami.group.accepted`.
    - **Group packet,** an ordinary packet (§6):
      - the header: header type 1, broadcast, destination type *group*, data;
      - hops 0;
      - the group's id (16);
      - context 0;
      - a token (§9) under the sender's group key.

      The token's plaintext, in order, with numbers big-endian:
      - counter (8);
      - expected-member map (8): bit *i*, counted from the least significant, is set when the group's *i*th member, its destinations in ascending order, is expected;
      - slot length in milliseconds (2);
      - class (1), the byte a single packet's message starts with;
      - message, at most 382 bytes.

      A 380-byte message makes a 467-byte packet.
    - **Group proof,** 84 bytes in all: a proof packet (§6), with:
      - header type 1, broadcast, destination type *single*;
      - hops 0;
      - the group packet's hash (§6) cut to 16 bytes as its address;
      - context 0;
      - the member's Ed25519 signature over that full hash (64);
      - its rank (1).

      The rank isn't signed: the sender checks the signature against the identity of the member with that rank, so a wrong rank proves nothing.
    - **Deterministic slots** follow Kagai et al. 2026, which kept a 4-node consensus group collision-free at SF10 (about 1.44 s per slot for 120-byte packets).
- **Frame-sized messages:** on LoRa, losses rise sharply above about 124 bytes per frame (as cited in that paper). Kouneli reports the largest single-frame payload per interface so applications can keep frequent messages within one frame.
- **Link quality reports:** recent loss, latency and capacity per peer, exposed to applications.

## 12. Public API

This is the contract Ithrane depends on. Changing it is a protected change in both repositories.

```rust
pub trait Network: Send + Sync {
    fn local_identity(&self) -> IdentityHash;
    fn max_payload(&self, to: &Destination) -> usize;
    async fn send(&self, to: &Destination, class: Priority, payload: Bytes)
        -> Result<SendReceipt, SendError>;
    async fn send_with(&self, to: &Destination, class: Priority, payload: Bytes, options: &SendOptions)
        -> Result<SendReceipt, SendError>;
    async fn send_transfer(&self, to: &Destination, class: Priority, payload: Bytes, urgency: Urgency)
        -> Result<SendReceipt, SendError>; // by default Err(Unsupported)
    fn define_group(&self, members: &[Destination]) -> Result<GroupId, GroupError>;
    fn forget_group(&self, group: &GroupId);
    async fn send_group(&self, group: &GroupId, class: Priority, payload: Bytes)
        -> Result<GroupReceipt, SendError>;
    fn subscribe(&self, aspect: &Aspect) -> Inbound; // bounded stream
    fn link_quality(&self, peer: &IdentityHash) -> Option<LinkQuality>;
    fn set_announce_data(&self, aspect: &Aspect, data: Bytes)
        -> Result<(), AnnounceDataError>;
    fn announces(&self, aspect: &Aspect)
        -> Result<Announces, AnnounceDataError>; // bounded stream
}

#[non_exhaustive]
pub enum SendError {
    PayloadTooLarge { max: usize }, // above max_payload; ask for chunked transfer
    NoPath,                         // no known path to the destination yet
    QueueFull { class: Priority },  // the outbound queue for this class is full
    RateLimited,                    // a §13 rate limit applies
    NotPermitted,                   // no allowed interface can carry it (§7, §13)
    Closed,                         // the node is shutting down
    Unsupported,                    // this node doesn't offer the operation yet
    UnknownGroup,                   // no group with this id is defined here
    HoldFull,                       // the node holds as many messages as it may; try later
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct SendOptions { /* opaque */ }

impl SendOptions {
    pub fn new() -> Self;                            // as send
    pub fn hold(self, hold: Duration) -> Self;       // hold until delivered, at most 7 days
    pub fn held_for(&self) -> Duration;              // the hold; zero for a plain send
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Urgency {
    #[default]
    Normal,                         // refused on low-bandwidth interfaces (§13)
    Necessary,                      // sent on them too
}

#[non_exhaustive]
pub enum GroupError {
    Empty,                          // no members
    TooManyMembers { max: usize },  // above the members a group may have
    TooManyGroups { max: usize },   // above the groups a node may hold
    Closed,                         // the node is shutting down
}

#[non_exhaustive]
pub enum AnnounceDataError {
    TooLarge { max: usize },        // above 256 bytes
    Reserved,                       // data opening with Kouneli mode's 0x00 a m i
    ReservedAspect,                 // ami.node, Kouneli mode's own
    TooManyAspects,                 // data held for 16 aspects already
    TooManyStreams,                 // 16 announce streams already
    Closed,                         // the node is shutting down
    Unsupported,                    // this node doesn't offer the operation yet
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HeardAnnounce {
    pub destination: Destination,
    pub identity: IdentityHash,
    pub emission_time: u64, // Unix seconds, signed (§8)
    pub data: Bytes,        // the application's bytes, Kouneli mode's field stripped
}

pub fn group_id(members: &[Destination]) -> GroupId; // the same on every node

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SendReceipt { /* opaque */ }

impl SendReceipt {
    pub fn delivery(&self) -> Delivery;        // now, never waits
    pub async fn delivered(&self) -> Delivery; // waits until it is no longer Pending
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct GroupReceipt { /* opaque */ }

impl GroupReceipt {
    pub fn new(results: Vec<(Destination, Result<SendReceipt, SendError>)>) -> Self;
    pub fn members(&self) -> &[(Destination, Result<SendReceipt, SendError>)]; // each member tried
    pub fn delivery(&self) -> GroupDelivery;          // now, never waits
    pub async fn delivered(&self) -> GroupDelivery;   // waits until none is pending
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GroupDelivery {
    pub delivered: usize,   // receipts Delivered
    pub unconfirmed: usize, // receipts Unconfirmed
    pub pending: usize,     // receipts still Pending
    pub not_sent: usize,    // members whose send returned an error
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Delivery {
    Pending,     // sent; no answer yet
    Delivered,   // the destination's node took it: a signed proof, or the link's acknowledgement
    Unconfirmed, // no answer is coming: the wait ran out, the link closed, or the node stopped
}
```

Rules:

- `payload` above `max_payload` is rejected with `SendError::PayloadTooLarge`, never silently split. Applications ask for chunked transfer explicitly, with `send_transfer`.
- A `SendReceipt` starts `Pending` and changes once, to `Delivered` or `Unconfirmed`, never back. `Delivered` means the destination's node accepted the message for its application, not that the application has read it. `Unconfirmed` doesn't mean lost: the message may still have arrived. `delivered` needs no particular async runtime. Nodes prove the single packets they receive by default, and wait for a single packet's proof for a time set in node configuration, 10 seconds by default.
- Every inbound stream is bounded. Its capacity comes from node configuration: a default per stream, optional overrides per aspect, and a total in bytes across all streams.
- When a stream is full, the message to drop is chosen from the queued messages and the arriving one: the lowest priority class present, and within that class the oldest. Every drop is counted. A lower class never displaces a higher one.
- A stream yields higher classes first and, within a class, messages in the order they arrived at this node. No other order is guaranteed: not across classes, not across senders, and not the order a sender sent in.
- `Inbound` offers `try_recv`, which never waits, and `async fn recv`, which waits for the next message. After the node closes, `recv` still returns the messages already queued, then `None`. Both follow the order rule above. Neither needs a particular async runtime, and no runtime type appears in this API. `Inbound` also reports how many messages are queued and how many have been dropped.
- A group is defined by its members' destinations. Its id is `group_id(members)`: the first 16 bytes of SHA-256 over the ASCII bytes `ami.group`, then each distinct member's destination in ascending byte order. Every node that defines the same list gets the same id, and a changed list is a new group. A node holds at most 16 groups of at most 64 distinct members each.
- `forget_group` removes a group for every caller on the node. Forgetting an unknown id does nothing, and receipts already returned stay valid.
- `send_group` fails as a whole only when the node is closed, the group isn't defined here, or the payload is above the smallest `max_payload` among the members it sends to. Otherwise every member is tried, in an order that starts one place later on each send, and each member's result is in the `GroupReceipt`: one member's failure never stops the others. The node's own destinations are left out of the send and the receipt.
- `GroupReceipt::delivered` with no members returns at once.
- How a group send travels is internal and may change by interface (ADR 0011, ADR 0016): one copy per member, or on LoRa one transmission to the members that hear the sender directly (§11). The API and the receipt stay the same. A node that offers group delivery proves the group packets it takes whether or not it proves single packets, and the receipt of a member that a group packet covers waits for that packet's deadline (§11), not the single-packet proof wait. A group send's message may reach a member more than once.
- `send` is `send_with` with `SendOptions::new()`.
- `send_transfer` sends a payload of up to 8 MiB less one byte as a chunked transfer over a link, which the node opens if it has none to the destination; above that it returns `PayloadTooLarge`. The destination's stream receives it whole, in its class, as one message, and its bytes count against the stream total like any message. A node that doesn't open links, or whose path to the destination is on an interface that may not carry it (§7, §13), returns `NotPermitted`.
- A transfer's receipt is `Delivered` once the destination's node has the whole payload, has checked it and has queued it on the destination's stream, and `Unconfirmed` if the destination refuses it, its stream drops it as it arrives, its link closes first, or the node stops. Transfers to one destination go one at a time, in the order sent. A node holds at most 4 transfers per destination and 32, or 32 MiB, in all, waiting or in progress; past them `send_transfer` returns `QueueFull`. Transfers take no hold, aren't kept across restarts, and a dropped transfer starts again only when the application sends it again.
- A send with a hold keeps the message for up to that long, at most 7 days, and sends it again when its recipient appears, until the recipient's proof or its link's acknowledgement arrives, or the hold ends (ADR 0012). It never returns `NoPath`: with no path or no keys yet, the message waits for the recipient's announce. Each attempt is encrypted afresh, goes over an open link if there is one, never opens one, and attempts are spaced at least one proof wait apart, doubling, 16 at most. The receipt stays `Pending` while held, becomes `Delivered` on the proof or acknowledgement of any attempt, and `Unconfirmed` when the hold ends, the attempts run out or the node closes. A hold of zero is `send`.
- A held message may arrive more than once, since a proof can be lost after its message arrived. Held messages aren't kept across restarts.
- A node holds at most 32 messages for each destination and 512 in all; a send with a hold past either returns `HoldFull`.
- `set_announce_data` sets the data the node's destination for `aspect` announces (ADR 0018). Above 256 bytes it is refused, never cut short. It may be called before `subscribe`, and the data then goes in the destination's first announce. Empty data clears it, which revokes nothing a node already heard. Data opening with Kouneli mode's bytes `0x00 a m i`, data for `ami.node`, and data for more than 16 aspects at once are refused. The data isn't kept across restarts.
- A change is signed into a fresh announce on every interface as soon as the node's pace allows: 5 at once, then one a minute, taken by every announce the node signs (§8). Until then, path requests are answered with the announce last sent.
- An announce carries Kouneli mode's field when the node offers it (§11), then the application's data. `HeardAnnounce::data` is the signed bytes after the announce's random hash, a ratchet included if the context flag says there is one, with a leading Kouneli-mode field of any version stripped. A reference sender's stamp stays in it. Kouneli checks only that the identity's key signed it: applications make their data self-delimiting and check that it names the announcing identity.
- `announces` yields every verified announce for the aspect's name, from any identity but the node's own, that is later by emission time than the last it delivered for that destination, whatever routing did with it. The node remembers the last delivered for 4,096 destinations, forgetting the one updated longest ago. It registers no destination. Handles to one aspect share one stream, and a node has at most 16.
- An announce stream holds 256 announces, bounded apart from the message streams' total. A newer announce for a destination already queued replaces it in place; when the stream is full, the oldest is dropped and counted. It yields announces in the order they arrived; nothing orders them by emission time across destinations. `Announces` offers `try_recv` and `async fn recv` as `Inbound` does, and after the node closes yields what it holds, then `None`.
- The API is identical in the real backends and the simulator.
- Conformance test vectors for this API live in `spec/vectors/` and are shared with Ithrane.

## 13. Abuse and resource limits

- Per-identity and per-interface rate limits on announcements, packets and storage in relays.
- Proof-of-work or membership tokens for announcements may be added if spam appears in testing; not in v0.
- Store-and-forward caps what is held per destination and in total, and drops messages whose hold has ended: on the sending node, and per sender too on store nodes if they are added (ADR 0012).
- Transfers are refused on low-bandwidth interfaces, those under 1 Mbit/s, unless the application marks them `Urgency::Necessary`.
- A receiver shares its room for incoming transfers fairly between links: a link within its share is never dropped to make room for another. A tenth of each interface's inbound budget serves each flow's first packets in a second, and a transfer leaves room on its link for messages to the same destination (ADR 0020).
- Interfaces of 1 Mbit/s or more get ten times the inbound budget, under a budget for all of them together, and a link carrying a transfer over one may take up to 64 messages ahead when its receiver allows it. Messages held ahead of a gap stay within a bound over every link, and slower interfaces keep their limits whatever a peer sends (ADR 0020, D147).
- On an interface with an access code, a packet is dropped before it is parsed if it lacks the flag, is no longer than its two header bytes and code, is longer than the maximum and its code, or carries a code that doesn't check. On an interface without one, a packet with the flag is dropped. Drops are counted, and the sender isn't told.

## 14. Platforms

| Platform | Phase | Role |
| --- | --- | --- |
| Linux daemon (`kounelid`) | 1 | Every role, including relays and Ithrane validator boxes |
| Android | 2 | Client, plus relay while charging |
| Browser (WASM + gateway) | 3 | Client through a WebSocket gateway: an end node, whose keys last for the page or are kept in the origin's storage, as the application chooses |
| iOS | 4 | Client while the app is open |

## 15. Verification

| Technique | Covers |
| --- | --- |
| Unit and property tests | Parsing, encoding, routing tables, limits |
| Fuzzing | Every parser and interface frame decoder |
| Interop tests | Compatibility mode against the reference Reticulum daemon, pinned version |
| Simulator | Link models with loss, delay, LoRa airtime and duty cycles; partitions and rejoin |
| Real hardware | At least three RNode radios and two Raspberry Pis, before Phase 3's field test |
| Mutation testing | `kouneli-wire`, `kouneli-route`, `kouneli-link` |

Measured throughput and latency from real hardware are due before Phase 3's field test, and are published as soon as they exist: Ithrane's design depends on them. Until then the RNode driver is built and tested with the radio off.

## 16. Phases and gates

| Phase | Builds | Gate to move on |
| --- | --- | --- |
| 0 | Repo, harness, spec, simulator skeleton | Every harness rule rejects its fixture |
| 1 | Public API over Kouneli's own Reticulum-compatible backend; TCP, UDP, LoRa (RNode, with the radio off until real hardware confirms the device); Linux daemon | Interop with reference Reticulum |
| 2 | Android bindings; Bluetooth LE phone to phone; priority classes | Phase 1 interop suite passes on Android over TCP and UDP; Kouneli to Kouneli over Bluetooth LE phone to phone; PRIO-1 and PRIO-2 tests pass |
| 3 | Group delivery, store-and-forward, browser gateway, serial radio; LoRa on real radios | Real-radio measurements published; Ithrane zone traffic runs over Kouneli in a field test, including delivery to a node that was out of range |
| 4 | iOS, security review | External review findings closed |

## 17. Open decisions

| Decision | Default | Decide by |
| --- | --- | --- |
| License | Decided (D143): Apache-2.0 OR MIT dual license | Done |
| Reticulum license review outcome | Reimplement only from public behavior | Before the first release is published, unless the human decides in D143 to publish without it |
| Spam control for announcements | Rate limits only | After Phase 1 field data |
