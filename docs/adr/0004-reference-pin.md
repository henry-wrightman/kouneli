# ADR 0004: Pin the reference Reticulum at rns 1.6.0

Status: accepted (2026-11-14) for the Phase 1 MVP. The pin stays at 1.6.0 for good, and Kouneli makes no stamps (ADR 0019), so the plans below to move it no longer hold. Each fact marked *observe* below is confirmed or corrected by the interop rig (Phase 1 item 5); the first results are under "Observed by the interop rig".

## Context

Spec §4 and §15 pin compatibility mode to one version of the reference implementation and test against it (COMPAT-1). Spec §5, §6, §8 and §9 mark several facts *verify*, and Ithrane sizes its messages from §6.

**Sources.** These facts come only from public descriptions, as spec §4 requires:

- the package index entry for `rns` (pypi.org/pypi/rns/json)
- the reference's GitHub release notes
- the manual's Understanding, Reference and Interfaces pages (markqvist.github.io/Reticulum/manual)

Nothing was taken from the reference's source code, and nothing was downloaded or run. They were read on 2026-11-14. That holds for the facts this ADR had on that day. Two later sections also draw on the source and say where: "Stamps and link costs" and "Interface access codes, described" ([`provenance.md`](../provenance.md) lists every such reading).

## Decision

**Pin `rns` 1.6.0,** released 2026-11-07. Pip installs it with hash checking, into its own virtual environment:

| File | SHA-256 |
| --- | --- |
| `rns-1.6.0-py3-none-any.whl` | `fcf2d07eebafea7e56a94542bd74646e451b0f33bb3efb5f914bbbba38b39f36` |
| `rns-1.6.0.tar.gz` | `aa99d550dacd0c895d81cac6d0740fbd8e89bdb3d452c555a51ef2305a6e5e4d` |

Its declared dependencies are `cryptography` and `pyserial`. The rig pins those by hash as well.

**Why not 1.5.7,** the last release before stamps (see Consequences)? 1.6.0 is the newest release. The stamp changes after it are only planned, so there is no later release to pin to, and an older pin would only age faster. 1.6.0 checks stamps without requiring them, so the MVP can interoperate without producing them. The pin will have a short shelf life, because stamp enforcement is the next planned change.

**The reference has no protocol version.** The documents name none apart from the package version, so "the pinned version" in spec §4 means a package release.

## Facts recorded

*Stated* means the documents say it. *Inferred* means it was worked out from stated numbers. *Observe* means the interop rig must confirm it.

**Identity and addressing (§5)**

- An identity is an X25519 key and an Ed25519 key, 32 bytes each, so the public key is 64 bytes. *Stated*
- Hashes are SHA-256. Identity and destination hashes are truncated to 16 bytes. *Stated*
- Names are an app name followed by aspects, joined with dots. *Stated*
- The name hash is 10 bytes, worked out from the size of an announce. *Inferred; observe*
- Exactly what goes into a destination hash. *Observe*

**Packets (§6)**

- The flags byte, from the most significant bit:

  | Bits | Field | Values |
  | --- | --- | --- |
  | 7 | Interface access code present | |
  | 6 | Header type | |
  | 5 | Context flag | |
  | 4 | Propagation type | broadcast, transport |
  | 3–2 | Destination type | single, group, plain, link |
  | 1–0 | Packet type | data, announce, link request, proof |

  *Stated*
- After the flags byte come a hops byte, one 16-byte address (header type 1) or two (header type 2, where the first is the transport ID), and a context byte. *Stated, except naming the transport ID, which is inferred*
- So the headers are 19 and 35 bytes. *Inferred*
- An interface access code of 1 to 64 bytes follows the first two bytes when the flag is set. *Stated*
- The MTU is 500 bytes. *Stated*
- The payload limits are:
  - plain packets: 464 bytes. *Stated*
  - encrypted single packets: 383 bytes. *Stated*
  - links: about 415 bytes. *Inferred; observe*

  The manual's packet description allows up to 465 bytes of data. The 464-byte limit appears to leave room for the 35-byte header a relay may add and one byte of interface access code. The encrypted limit appears to also leave room for a 32-byte ephemeral key, a 16-byte IV and a 32-byte HMAC, with padding to 16-byte blocks. *Inferred*
- Link MTU discovery can raise a link's MTU above 500 bytes. *Stated*
- Context byte values. *Observe*

**Announces (§8)**

- An announce carries:
  - the destination hash
  - the public key
  - a name hash
  - a random part
  - optional app data
  - an Ed25519 signature
  - a 32-byte ratchet key, if ratchets are on

  The aspect names are not sent. *Stated*
- A minimal announce is 167 bytes. *Stated*
- Since 1.6.0, announces may carry stamps and a link-request cost. *Stated; where they sit: observe*
- Whether the random part holds a timestamp, and how a node decides which announcement is newer. *Observe*

**Links (§9)**

- The handshake is three packets:
  - **Link request** (83 bytes) carrying the initiator's ephemeral keys.
  - **Proof** (115 bytes) carrying the responder's X25519 key and a signature from the destination's key over the link ID and that key.
  - **RTT packet** (99 bytes).

  *Stated*
- The link ID is a hash of the link request. *Stated; exact input: observe*
- Transport nodes verify a relayed link proof before they use it. *Stated*

**Encryption (§9)**

- The token format is Fernet without its version and timestamp fields: AES-256-CBC with PKCS7 padding, HMAC-SHA256 and a random IV. *Stated*
- Key exchange uses HKDF. *Stated* How its output feeds the token's keys, and HKDF's parameters. *Observe*
- The token adds 48 bytes plus padding. *Inferred*

**Relaying (decision register D21)**

- Transport nodes relay announces with one more hop and their own transport ID. *Stated in outline*
- Relay delays, retries, whether a node relays on the interface the announce arrived on, and whether the context byte is kept or changed on relay. *Observe*

**Optional features the MVP leaves out**

- **Ratchets** are turned on per destination. They rotate every 30 minutes, and a received ratchet expires after 30 days. *Stated* Senders appear to encrypt to the newest ratchet key announced. *Inferred; observe* The MVP must still accept announces that carry a ratchet key.
- **Interface access codes** sign each packet with a key derived from a network name or passphrase. *Stated* They are deferred under decision register D12.

## Consequences

- **Spec patch for the human.** These facts update spec §4 (no protocol version), §6 (the full flags byte and the payload limits) and §8 and §9 (relayed link proofs are verified; the token format). The facts marked *observe* keep their *verify* markers.
- **Ithrane.** `max_payload` for an encrypted single packet is 383 bytes. Ithrane's 380-byte cap covers its whole payload, including its own message tag, so it fits with 3 bytes to spare.
- **Stamps.**
  - The release notes plan the rollout. Neither later release existed when this was written; 1.6.2 came out on 2026-12-02, so Kouneli doesn't interoperate with the current release by default:
    - 1.6.1 sends stamps by default but doesn't require them.
    - 1.6.2 requires them, dropping announces, path requests and link requests that lack them.
  - Before the pin moves to 1.6.2 or later, Kouneli must generate and check stamps.
  - That conflicts with spec §13, which leaves proof of work out of v0. It needs a spec change when the pin moves.
  - Until then, Kouneli accepts stamps it receives and produces none.
  - In 1.6.0, a destination may set a cost for link requests, and an operator may turn on stamping and enforcement. *Observed (2026-11-17):* with default settings the cost is neither announced nor enforced, so Kouneli opens links. With enforcement on, the reference ignores Kouneli's announces, which carry no stamp. See "Stamps and link costs" below.
- **The interop rig (item 5)** confirms every *observe* fact by capturing the pinned reference's packets. It also produces the known-answer values for `kouneli-crypto` and `kouneli-wire` (items 7 and 8).
- **Moving the pin** is a deliberate PR that updates this ADR's hashes, reruns the interop suite, and reruns `interop/known_answers.py` so the known answers come from the new release.
- **License.** The reference uses the "Reticulum License". The spec §17 review of it remains deferred (decision register).

## Observed by the interop rig (2026-11-16)

The rig (decision register D49) ran the pinned reference against `kounelid` on 127.0.0.1 over TCP and captured every frame. These facts are now confirmed or corrected:

- **Name hash and destination hashes (§5).**
  - The name hash is 10 bytes: an announce's payload is 148 bytes, the public key (64), name hash (10), random part (10) and signature (64). *Confirmed*
  - The reference takes Kouneli's announces, so Kouneli derives single destinations the same way. *Confirmed*
  - A plain destination is the SHA-256 of its name hash, cut to 16 bytes: `rnstransport.path.request` is `6b9f6601…` and `rnstransport.tunnel.synthesize` is `91bf0910…`. *Confirmed*
- **Announces (§8).**
  - A minimal announce is 167 bytes.
  - With default settings, 1.6.0 announces carry no stamp and no ratchet, so the strict parser (§6) takes them.

  Both directions work. *Confirmed*
- **Path requests (D44).**
  - The reference answers Kouneli's request (a plain data packet to `rnstransport.path.request` carrying the destination and a 16-byte tag) for its own destination with its announce, context `0x0B`. *Confirmed for a reference that isn't a transport node*
  - The reference's own requests weren't captured.
- **Single packets (§9, D22).**
  - Both directions open. A 10-byte plaintext travels as 96 bytes: the ephemeral key (32), IV (16), one AES block (16) and HMAC (32).
  - The HKDF use and token layout therefore match. *Confirmed*
- **Delivery proofs (D47).** *Corrected*
  - The reference proves a single packet with an implicit proof: the 64-byte signature alone, to the packet's hash cut to 16 bytes, context 0.
  - The signature is over the packet's full 32-byte hash. *Confirmed by verifying a captured proof*
  - The reference takes implicit proofs. *Confirmed by an interop test.* It also took Kouneli's explicit 96-byte proofs. *Observed once, by running that test against the code before D52; not in the suite.*
  - Kouneli used to read only explicit proofs, so it ignored the reference's. Since D52 it reads both and sends implicit ones.
- **Links (§9, D23).** *Corrected*
  - The reference adds 3 signalling bytes to both its link request (67 bytes, seen as `20 40 00`) and its link proof (99 bytes, seen as `20 01 f4`). Read as a 3-bit field and a 21-bit MTU, they say 16,384 in the request and 500 in the proof. *Inferred*
  - The reference signs the link ID, its X25519 key, its Ed25519 key and the signalling bytes. *Confirmed by verifying a captured proof's signature against each candidate*
  - The link ID is the hash of the request without the signalling bytes. *Confirmed by hashing a captured request and comparing with the reference's own link ID*
  - The reference takes Kouneli's 64-byte request, but answers with signalling. Kouneli's strict parsers refused both the longer request and the longer proof, so no link opened in either direction. Since D50 Kouneli takes them, and links open both ways.
- **Messages on links (D24).**
  - The reference's channel reads Kouneli's envelope: a 2-byte message type, a 2-byte sequence number and a 2-byte length, sealed in context `0x0E`. It takes Kouneli's types 1 and 2 as user message types, and hands over Kouneli's frame (D26) unchanged. Kouneli reads the reference's envelope the same way. *Confirmed both ways*
  - Each side acknowledges a message with a 96-byte proof on the link, context 0: the packet's hash, then a signature. Each side takes the other's acknowledgement, so neither resends. *Confirmed*
- **Keepalives and closing (D25).** D25's guess about the keepalive's form is confirmed. The close timing is new.
  - **Keepalive form.** The reference's keepalive is one byte in the clear, context `0xFA`: `0xFF` to ask. *Confirmed*. The answer is presumably `0xFE`. *Inferred*: it was never seen, because Kouneli doesn't answer. Kouneli's own keepalives are sealed and counted.
  - **Keepalive timing.** The initiator asks after about 205 times the link's round trip (360 / 1.75), at least 5 seconds; presumably at most 360. *Inferred from 5 seconds at about 1 ms, 14.1 seconds at 69 ms, and none within 95 seconds at 1 and 3 seconds*. The slower round trips came from `frame_proxy.py`'s delay: 0.025, 0.5 and 1.5 seconds each way.
  - **When it closes.** Unanswered, it asks again one interval later. About 5 seconds after that, it closes the link with a sealed close packet, context `0xFC`, 80 bytes. A reference responder closes a link it hears nothing on after about as long, so Kouneli's 6-minute keepalives (D25) never keep one open. *Observed: 15 seconds on 127.0.0.1, 34 at 69 ms*
  - **Kouneli's side.** Kouneli takes the reference's close packet. Its next send goes as a single packet and opens a new link, so nothing is lost. D51 records why Kouneli doesn't adopt these keepalives.
- **UDP (D28).** *Confirmed both ways, unicast on 127.0.0.1*
  - Each datagram carries one packet, with no framing, between Kouneli's UDP interface and the reference's `UDPInterface`.
  - Announces, path requests, single packets, links, link messages and delivery proofs all cross.
  - UDP has no connection, so neither side announces when the other appears. A node that starts after its peer finds it by asking for the path. Each side answers the other's request for its own destination (D44).
  - Broadcast isn't tested: Kouneli's socket bound to the unspecified address, and a socket hearing its own broadcasts (D28).
- **On connecting,** the reference sends a plain packet with a 176-byte payload to `rnstransport.tunnel.synthesize`. Kouneli ignores it. *Observed*

The `interop_frames` tests check the frame sizes on every run: announces, single packets and their proofs, link requests and proofs, the tunnel packet, and link acknowledgements. The keepalive and close sizes rest on captures, not tests.

## Observed with the reference as a transport node (2026-11-17)

The reference ran with `enable_transport` as a TCP server, with two `kounelid`s connected to it through `frame_proxy.py`.

- **Relaying announces (D21).**
  - It relays an announce with a type-2 header and its own transport ID, one more hop, and the context byte and random part unchanged.
  - It sends the relay on every interface, including the one the announce came in on, and sends it once more about 6 seconds later.

  *Observed*
- **Forwarding packets.** A packet that `kounelid` addressed to it with a type-2 header leaves for a neighbour one hop away with a type-1 header and one more hop. Links and single packets cross. *Confirmed by an interop test*
- **Answers for others (D44, D45).** Asked by `kounelid` for a destination in its path table, it answers with that destination's announce:
  - context `0x0B`;
  - a type-2 header with its own transport ID;
  - the original random part.

  *Confirmed by an interop test*
- **How announces are ordered (§8).** *Corrected*
  - The reference's random part is 5 random bytes, then its emission time: Unix seconds as a 5-byte big-endian number. Three of its announces 3 seconds apart ended `…713c`, `…713f` and `…7142`.
  - Over one connection, it took a new announce for a destination only when those last 5 bytes were higher than any earlier one. Of 11 random ones from Kouneli, it took the 4 that were each a new highest. It took all 11 from a test build that wrote the time there.
  - Kouneli filled all 10 bytes at random, so a reference dropped most of its later announces, and kept the old path after Kouneli restarted or moved. Spec §8 now requires the layout and increasing times, Kouneli follows it (decision register D58), and an interop test checks that the reference takes each fresh announce from a restarted `kounelid`.
- **Still to observe:**
  - With time-based announces 9 seconds apart, the transport node took all 11 but relayed only the first 6. It may limit how often it relays a destination's announces.
  - When each announce came over a new connection, which ones it dropped depended on more than their times.

## Stamps and link costs (2026-11-17)

The reference instance has two settings, `enable_stamping` and `enforce_stamps`, both off by default; a destination sets its own link-request cost with `Destination.set_link_cost`. Observed with the pinned 1.6.0 run as a separate program, and pinned by `interop_costs`:

- **With default settings, nothing is stamped or enforced.** With the link cost at 0, 8 and 16, every announce was the same 148 bytes, with no app data, and Kouneli took each. With a cost of 8, Kouneli's link request, which carries no stamp, opened a link, and its single packet arrived. *Confirmed by an interop test*
- **With stamping on, announces carry a stamp, and Kouneli takes them.** 18 bytes follow the signature, where app data goes: a byte `0xc1`, a zero byte, 14 bytes (the reference's `STAMPLENGTH`) and two zero bytes. The signature covers them, so Kouneli's verifier, which signs over app data, accepts the announce; they reach Kouneli as the announce's app data, which no application sees yet. They were the same in every announce, and a link cost set later didn't change them. Making the stamp takes work, and the announce waits for it: at the reference's default value of 25, about a minute on one core on average, often more. *Confirmed by an interop test; the layout is observed, not explained*
  - **2026-11-20.** The interop driver now asks for stamps of value 8 (`[stamps] destination_value`), which take a moment, because value 25 made `interop_costs` fail when the stamp took longer than its wait. In a capture at value 8, with no link cost set, the 18 bytes had the same shape, but the last two were `0x80 0x0c`, not zeros. In the pinned source, those two bytes are the destination's announced link cost in fixed point, low byte first: 12.5 here, the default when none is set. That doesn't match the earlier observation that a later link cost left them unchanged, which isn't explained yet. *Observed*
- **With enforcement on, the reference ignores Kouneli's announces,** which carry no stamp. Kouneli still learns the reference's path from its stamped announce, but the reference never learns Kouneli's, so it can't reach Kouneli. *Confirmed by an interop test*
- So with default settings, which the reference ships, Kouneli interoperates. An operator who turns on enforcement shuts Kouneli out until Kouneli makes stamps. When the pin moves to a release that stamps or enforces by default (see Consequences), `interop_costs` fails.

## Known answers (2026-11-17)

`interop/known_answers.py` calls the reference's library, run as a separate program, on fixed inputs, and Kouneli's tests check the values it writes (Phase 1 items 5, 7 and 8):

- **`kouneli-crypto`:** SHA-256 and the truncated hash, HKDF-SHA256 (64 bytes, with salt and context, and with neither, as links and single packets use), X25519 public keys and agreement both ways, and an Ed25519 public key and signature. Kouneli produces each byte for byte; Ed25519 is deterministic, so Kouneli's signature is the reference's. Kouneli also opens the reference's token. *Confirmed*
- **`kouneli-wire`:** a 64-byte secret gives the same public keys and identity hash in both, so the secret's layout matches (X25519, then Ed25519). The name hash of `ithrane.zone` and the destination hash match. The reference's signed announces, without and with app data, verify and re-encode to their exact bytes, and the app data reads back. The emission time reads as the time it was made. *Confirmed*
- **`kouneli-link`:** a single packet the reference sealed for that identity opens to its plaintext. *Confirmed*
- A token, a sealed packet and an announce carry randomness or the time, so they are recorded once and checked by opening or verifying, not reproduced.

## Interface access codes (2026-11-30)

ADR 0017 decision 5 asks for the reference's interface access codes to be observed before Kouneli builds them, from behaviour and public descriptions, not its code. `interop/ifac_capture.py` ran two pinned 1.6.0 peers on 127.0.0.1, a TCP server and a client, joined through `frame_proxy.py`. Both ends were the reference, since Kouneli drops a packet with the flag. In each variation each side announced, then the client sent the server one packet. The access settings are the ones the manual names on an interface: `network_name`, `passphrase` and `ifac_size`, in bits. `interop/captures/ifac.jsonl` keeps every frame, both peers' destinations, identities and public keys, the settings, what each side received, and the reference's log lines. Fifteen variations ran:
- no code;
- a name, a passphrase, and both;
- both at 8, 16, 64, 128, 256 and 512 bits;
- a different passphrase, name or size on each side;
- a code on one side only.

- **The flag:** every packet sent on an interface with a code has the top bit of its first byte set, and none sent without one does. *Observed*
- **The size:** a code adds exactly `ifac_size / 8` bytes to every packet, from 1 byte at 8 bits to 64 at 512. Over TCP, with no size given, it adds 16. The manual says only that the default suits the interface. *Observed*
- **Matching settings pass:** with the same name, passphrase and size on both sides, announces, the packet and its proof all arrived. That held with a name alone, a passphrase alone, or both. *Observed*
- **Anything else is dropped, silently and both ways.** The connection stays open. The reference logs each drop as an "IFAC violation" at debug level, in these cases:
  - **Invalid code:** a different passphrase, a different name, or a different size, where 64 and 128 bits don't meet. A size mismatch counts as an invalid code, so a receiver evidently reads its own size of code. *Observed*
  - **Missing flag:** a packet without the flag on an interface with a code. *Observed*
  - **Unexpected flag:** a packet with the flag on an interface without one. Kouneli already does the same (`ParseError::UnsupportedFlags`). *Observed*
- **The rest of the packet is masked.** With a code, neither peer's destination hash appears anywhere in a frame. The other seven bits of the first byte and the hops byte look random. Without a code both appear in the clear. *Observed*
- **The mask differs from packet to packet.** Some plaintext prefixes are known:
  - each side's announce: `01 00`, its destination, context 0;
  - the client's packet: `00 00`, the server's destination, context 0;
  - a 19-byte plain packet the client sends first, the same in every run.

  Taking the code to sit right after the first two bytes, as the manual says, these prefixes give each frame's mask over the header, destination and context. Under one name and passphrase, every packet's mask was different. So it isn't a fixed keystream per network: it depends on the packet, presumably through its code. *Inferred*
- **Not observable from behaviour, and not in the manual.** The manual says the interface derives an Ed25519 signing identity from the name and passphrase, signs the whole packet, and sends the signature, or part of it, as the code. It doesn't say:
  - how the name and passphrase become that identity, or how they combine when both are given;
  - which bytes are signed: before or after masking, with the flag set or not, and with the hops byte as sent or as received;
  - which part of the 64-byte signature a shorter code keeps;
  - how the mask is derived, and which bytes it covers.

  Kouneli needs all four to send a code the reference accepts or to check one it sends. The captures can confirm a description of them, but they can't produce one.

## Interface access codes, described (2026-11-30)

ADR 0017 decision 5 split the work clean-room: one session read the pinned 1.6.0 package's source and wrote only this prose; Kouneli's implementation is built from the prose by a session that never sees the source. Nothing here is the reference's code, names or comments. Every fact below is *Described (read from the pinned source)* unless it says otherwise. Below, *N* is the code's length in bytes and *P* is a packet as it would be sent without a code: its two header bytes (flags, then hops), then everything after them.

**1. From the settings to the keys.**

1. The settings are text. A value that is empty, or the four letters `None`, counts as not given (the second also logs a warning). `network_name` may also be spelled `networkname`, and `passphrase` `pass_phrase`; if both spellings are given, the one with the underscore wins. An interface has access codes when at least one of the two is given.
2. Encode each given value as UTF-8 and hash it with SHA-256, giving 32 bytes each.
3. Concatenate those hashes: the name's first, then the passphrase's. That is 32 bytes when one is given and 64 when both are. The order matters, and a missing value contributes nothing, not a hash of the empty string. So a name alone and a passphrase alone with the same text give the same keys.
4. Hash the concatenation with SHA-256. The 32 bytes are the input key material.
5. Run HKDF-SHA256 (RFC 5869, extract then expand) on that material with this fixed 32-byte salt, empty info, and an output length of 64:

   `adf54d882c9a9b80771eb4995d702d4a3e733391b2a0f53f416d9f907e55cff8`

   The 64 bytes are the interface's **access key**. It is used two ways, in full and in part:
   - **Signing key:** bytes 32 to 63 are an Ed25519 private key (the 32-byte seed of RFC 8032). Bytes 0 to 31 become an X25519 private key that access codes never use, because the reference loads the 64 bytes as an ordinary identity secret, X25519 first.
   - **Mask salt:** all 64 bytes are the salt for every mask (step 3.3 below).
6. Both ends need the same keys, so they need the same values given in the same fields. Nothing about the keys is sent.

The reference also signs the SHA-256 of the access key with the signing key and shows that signature in its status output. It never goes on the wire, and a compatible implementation needn't make it.

**2. The size.**

1. `ifac_size` is an integer number of bits. At 8 or more, the size in bytes is the bits divided by 8, rounded down: 12 gives 1 byte, 100 gives 12. Below 8 the setting is ignored and the interface's default applies.
2. There is no upper limit in the settings, but an Ed25519 signature is 64 bytes, so 512 bits is the largest working size. Above it, by reading, the reference's sending step fails with a logged error and the packet is not sent. Not run.
3. Defaults, in bytes, when `ifac_size` isn't given: 16 for TCP (client, server and each connected peer), UDP, the automatic local interface, the backbone, I2P and Weave interfaces; 8 for RNode (single and multi), KISS, AX.25 over KISS, serial and pipe interfaces. An interface type without its own default takes 16. The observed 16 over TCP matches.
4. A TCP server's or an automatic interface's per-peer interfaces take the parent's settings and size and derive the same keys.
5. The size is not sent or negotiated. Each end uses its own, which is why a size mismatch reads as an invalid code (above).

**3. Sending.** The code is added last, after routing has chosen the interface and set the hops byte, so it is made per interface for every packet sent, forwarded ones included.

1. **Sign.** Sign *P* exactly as it would go out without a code: the flags byte with its top bit clear (the reference never sets that bit in a packet), the hops byte as it is sent on this hop, and every following byte. Pure Ed25519, no prehash and no context. Ed25519 is deterministic, and the receiver depends on that (step 4.5).
2. **Code.** The code is the last *N* bytes of the 64-byte signature. For *N* up to 32 that is the end of its second half (the scalar *S*); at 64 it is the whole signature.
3. **Mask.** Run HKDF-SHA256 again: the input key material is the code, the salt is the 64-byte access key, the info is empty, and the output length is the length of the final frame, len(*P*) + *N*. The mask therefore differs with every packet, since every code does. Mask byte *i* applies to frame byte *i*.
4. **Assemble** the unmasked frame, len(*P*) + *N* bytes:

   | Offset | Length | Content |
   | --- | --- | --- |
   | 0 | 1 | *P*'s flags byte with the top bit set |
   | 1 | 1 | *P*'s hops byte |
   | 2 | *N* | the code |
   | 2 + *N* | len(*P*) − 2 | *P* from its third byte to the end |

5. **Mask it.** XOR every byte with the mask byte at the same offset, except the code at offsets 2 to 2 + *N* − 1, which stays in the clear; those mask bytes go unused. The flags byte and the hops byte are masked too, so the destination hashes, context and payload are all hidden.
6. **Keep the flag.** After masking, set the top bit of byte 0 again. On the wire byte 0's top bit is always 1, and its other seven bits are *P*'s flags XOR mask byte 0.
7. The frame then goes to the interface's usual framing (HDLC over TCP, KISS over serial, and so on), unchanged.

**4. Receiving.** These checks come before the packet is parsed, in this order. Each drop is silent toward the sender, counted, and logged at debug level.

1. A frame of 2 bytes or fewer is dropped as a protocol error, whatever the settings.
2. **No access code on this interface:** a frame whose byte 0 has its top bit set is dropped. Otherwise it goes on unchanged.
3. **Access code on this interface:** a frame whose byte 0 has its top bit clear is dropped. So is a frame of 2 + *N* bytes or fewer, with *N* the receiver's own size, so at least one byte must follow the code.
4. **Unmask.** The code is bytes 2 to 2 + *N* − 1. Derive the mask from it exactly as in step 3.3, with the frame's whole received length. XOR every byte outside the code with the mask byte at the same offset, then clear the top bit of byte 0. Drop the code. The candidate packet is unmasked bytes 0 and 1, then the unmasked bytes from offset 2 + *N* to the end.
5. **Check.** Sign the candidate packet with the signing key and take the last *N* bytes. If they don't equal the received code, the frame is dropped as an invalid code. The reference checks by signing again and comparing, not by verifying against a public key; a plain comparison, not a constant-time one. A different name, passphrase or size all fail here.
6. On a match, the candidate packet goes on to normal processing exactly as if it had arrived without a code. The hop count is incremented, routing happens, and so on, after this point, so the hops byte that was signed is the one the sender sent.

**5. Everything else a compatible implementation must match.**

- **Relaying.** A code belongs to one hop. A node that forwards a packet received with a code removes it and makes a new one with the outgoing interface's settings, signed over the packet with the hops byte it sends; an interface without a code sends the packet plain. Codes on different interfaces of one node are independent.
- **Sizes and the MTU.** The code is not counted in the MTU. The reference refuses to build a packet over its MTU (500 by default; a link can agree a larger one), and its data allowances reserve one byte, a code's minimum, so its largest packets with the longest header are 499 bytes before the code. With a code of *N* bytes a frame can therefore exceed the MTU by up to *N*. A receiver drops a packet whose length after the code is removed exceeds the interface's hardware MTU plus the receiver's *N*. Its TCP framing likewise drops frames over the hardware MTU plus *N*. Kouneli's limits must allow the code's extra bytes in the same way, or long packets the reference sends will be dropped.
- **Held packets.** Packets the reference holds and processes later, such as rate-limited announces, were checked on arrival and aren't checked again. Nothing about that is visible on the wire.
- **Discovery.** An interface marked discoverable may publish its `network_name` and `passphrase` in its discovery announces if `publish_ifac` is set, so other nodes can join it. That is a separate feature; access codes themselves send neither value.

**Checked against the captures.** A throwaway script, not committed, built only from the steps above (hashlib, HMAC and the `cryptography` package's Ed25519, without importing the reference), was run on `interop/captures/ifac.jsonl`. In that file, `a2b` means from the client, B, to the server, A, and `b2a` the reverse; the proxy names directions, not peers. *Confirmed by a script*:

- Of 65 frames, 57 carry a code. Each of the 57 was unmasked and its code verified with its sender's settings, and each was rebuilt byte for byte from its unmasked packet by step 3: 57 of 57, none failed. 45 come from the nine variations with matching settings, at sizes 1, 2, 8, 16, 32 and 64 bytes and the default 16; 12 come from the five mismatch variations.
- Each of the 26 unmasked announces names its sender's destination.
- Modelling each receiver by step 4 with its own settings, all 15 frames of the five mismatch variations are dropped (invalid code, missing flag or unexpected flag), and the other 50 are accepted, matching what each side was seen to receive.

## Not verified

- The interop rig observed only the facts listed in the previous section. Every other *inferred* and *observe* fact can still change.
- **Stamps beyond what was observed.** Whether the 18 bytes' layout changes with other settings or costs (the last two did, above), how a stamped link request looks, and where a later release puts stamps by default. If §6's rules would reject them, a spec patch must follow.
- The GitHub release notes were read in summary only. The stamp plan rests on that summary.
