# ADR 0017: Listeners open to the internet

Status: accepted (2026-11-29, the human), Phase 3 item 21 (D118). Decisions 1 to 4 and 6 change `kouneli-iface`, the runner and `kounelid`, with no spec change. Decision 5, access codes, needs the human's spec §6, §7 and §13 patch, and an observation of the reference first (ADR 0004). ADR 0019 ends decision 5's need to match the reference: radios and `kounelid` wait for a design of Kouneli's own. It revisits D28's "no eviction of a poor peer" and supersedes D12's "not in the MVP" for access codes.

## Context

**What Ithrane needs.** Ithrane is a public ledger: anyone may run a node and connect to others, but validators must keep reaching each other while strangers try to crowd them out. Kouneli carries its traffic, so Kouneli's listeners decide who can hold a connection and for how long. Who counts as a validator, the daemon's own API, peer scoring in consensus and fees against transaction spam are Ithrane's, not Kouneli's.

**What Kouneli has now.**
- **Exposure (D12).** Nothing listens unless `--listen` or `--gateway` is given, and only on the addresses given. The control socket is reachable only by the daemon's own user (D36).
- **Accepted TCP connections** (`TcpConfig`, D28): at most 16 per listener and 4 from any one address. One that yields no frame for 600 s is closed. A frame here is framing only: any 19 bytes or more between flags reset the timer, parsed or not. Dialled connections take no slot and have no idle timeout.
- **Writes, on any TCP connection:** one that waits 30 s for the peer to read closes it.
- **Budgets per neighbour:**
  - 100 inbound packets a second, which forwarded packets and proofs share (D30);
  - announces (D20), proof checks and checks on the node's own links (D62, D63);
  - path requests (D45, D46), links across the relay (D42) and remembered proofs (D48).
- **One interface table** in routing: 64 interfaces by default, at most 256 (D8). Accepted, dialled, UDP, radio and gateway connections all take from it, and one it can't take is closed and counted.
- **The browser gateway:** its own cap, handshake deadline, origin list and pings (D115, D116), and budgets its connections share (D117).
- **A score per interface** for failed announces. It is recorded, not acted on: muting an interface on a shared medium would let anyone silence it. D28 says scoring closes interfaces whose packets keep failing, which the code doesn't do, and this ADR doesn't change.

**What's missing.**
1. **IPv6 blocks.** The per-address limit counts exact addresses. One host usually holds a /64 or more, and a home connection often a /56 (256 /64s), so four addresses fill a listener.
2. **Holding slots is cheap.** A full listener refuses every newcomer, and keeping it full costs 19 bytes of junk per connection every 10 minutes. A shorter idle time or a first-frame deadline doesn't help, since junk passes both.
3. **No room kept for known peers.** Validators that dial each other keep their links; those that wait to be dialled can be shut out.
4. **The interface table can fill.** `kounelid` takes up to 64 `--listen` flags at 16 connections each, plus a gateway of up to 32. Two default listeners and a full gateway already reach 64, after which a validator's redial is refused. Spec §7 keeps the gateway below the table's size; nothing does that for TCP listeners.
5. **No access codes.** `kouneli-wire` refuses a packet with the access code flag (`ParseError::UnsupportedFlags`), so a private link between validators relies on a firewall alone.
6. **`kounelid` exposes none of the TCP limits.** Every `--listen` gets `TcpConfig`'s defaults. An application running the runner in-process can already set them per listener.

## Decisions (proposed)

### 1. Count connections per address block

- **Choice:** at most 4 connections from one IPv4 address or one IPv6 /64, and at most 8 from one IPv6 /48. An IPv4-mapped IPv6 address (`::ffff:a.b.c.d`), as a dual-stack listener reports it, counts as its IPv4 address; otherwise every IPv4 peer would fall in one block.
- **Options weighed:**
  - **Exact addresses (now):** IPv6 defeats the limit.
  - **IPv4 by /24:** many honest peers share one public address behind NAT, and a /24 lumps strangers together. One address is already a NAT's worth.
- **What it costs an attacker:** to fill a 16-slot listener alone, addresses in four /48s or four IPv4 addresses. That is still cheap, so decision 2 does the real work.

### 2. A full listener evicts from its most crowded network group

- **Choice:** when a listener is full, it groups its connections by network (IPv4 /16, IPv6 /32) and finds the group holding the most. If the newcomer's group would then hold fewer, the newcomer takes the slot of that group's newest connection; if several groups hold the most, the newest connection among them goes. Otherwise the newcomer is refused.
- **Why:** it doesn't depend on what a connection sends, which junk can fake. To keep a listener full against newcomers, an attacker needs connections spread over as many networks as there are slots, and must hold each one.
- **Not chosen:**
  - **Dropping the connection quiet longest:** junk keeps an attacker's connections fresh, so honest quiet peers go first.
  - **Dropping the never-spoken:** the same 19 bytes count as having spoken.
  - **Protecting connections the node found useful:** a connection whose packets the node accepted is worth more than one sending junk, but the interface can't tell without feedback from the engine. Left until decision 2 proves too weak. Access codes (decision 5) give it on private links.

### 3. Room kept for listed peers

- **Choice:** a listener may take a list of address blocks (CIDR), at most 256, and a number of slots kept for them. A connection from a listed block may use a kept slot when the shared ones are full, and isn't evicted for a newcomer outside the list. One from elsewhere never takes a kept slot. Listed peers are still within decision 1's limits.
- **A listener for listed peers only:** with the list and no shared slots, it refuses everyone else. That suits validators' private links on hosts where the operator can't set a firewall, such as a phone or some cloud hosts.
- **Why addresses, not identities:** a Reticulum interface carries no peer identity, so the listener can't know who is connecting until packets arrive, and proving an identity is a link's job. Ithrane authenticates validators by their identities and signatures in its own messages. The list only decides who may hold a socket.
- **Limits:** behind a proxy, load balancer or port forwarder every peer has the proxy's address, so the list protects nothing there. Listing a cloud provider's range gives its other tenants the kept slots.
- **A fuzz target** for the list's parser.

### 4. Room in the interface table for the node's own interfaces

- **Choice:** `kounelid` refuses a configuration whose accepted connections could fill the interface table. That means the listeners' caps plus the gateway's, plus one entry for each configured interface (dialled, UDP, radio), must fit within `max_interfaces`. To accept more, an operator raises the table, up to its 256.
- **Why:** an attacker filling the listeners must not also take the room a validator's redial needs.
- **Not chosen:** keeping room inside routing for dialled interfaces. That needs routing to know which interfaces were dialled, and `kounelid` already knows its whole configuration.

### 5. Interface access codes, compatible with Reticulum's

- **Choice:**
  - `kouneli-wire` builds and checks the reference's interface access codes; `kouneli-iface` may not depend on `kouneli-crypto`, so the checking goes through `kouneli-wire`'s API. The code is derived from a network name and passphrase and carried in each packet.
  - On an interface with a code, a packet without a valid one is dropped before any other parsing. On an interface without one, a packet carrying a code is dropped, as now.
  - A TCP listener, a dialled connection, a UDP interface, an RNode or a KISS TNC may each have one, its size a setting. The gateway can't: a code in a public page is public (D12).
- **On amateur interfaces:** whether a code is allowed under the no-encryption rule (§7) depends on whether it obscures the packet. That is decided with item 8's regulations, and codes are refused on amateur interfaces until then.
- **Before building:** observe the reference's codes from its behaviour and public descriptions, not its code (agent guide rule 5, ADR 0004): sizes, what is signed, where the code sits, and whether the rest of the packet is masked. Record it in an ADR 0004 addendum with captured vectors.
- **What it gives Ithrane:** validators' private links stay closed to anyone without the network's code, with no firewall, and stay compatible with reference nodes on the same network.
- **The spec:** §6 says the flag exists; §7 and §13 would say which interfaces may take a code and that packets without one are dropped. The human's patch.
- **A fuzz target** for the new parsing.

### 6. `kounelid` sets the listeners' limits

- **Choice:** `--listen-connections N`, `--listen-per-address N`, and `--listen-peers FILE` with `--listen-kept N` (decision 3), each applying to every `--listen`, checked against decision 4. Out-of-range values are refused, not lowered, as other flags are. Per-listener flags wait until someone needs two listeners with different limits; the runner already takes a `TcpConfig` for each.
- **Access codes** get their own flags once decision 5 lands.

### Not proposed: a cooldown after a close

A minute's ban on a block whose connection idled out or was evicted would hit every honest peer sharing it, behind a carrier-grade NAT or in a shared /64. Any bounded memory of banned blocks is also flushed by an attacker holding enough of them. Decision 2 makes a reconnecting attacker cost an accept and a close, which is cheap enough without one.

## Order

1 and 4, then 6 (small, and they shut the cheapest attacks), then 2, then 3, then 5, which is the largest and comes after its observation. Each is its own PR with tests first.

Changes to `kouneli-iface`, the runner and `kounelid` merge after CI and an agent's review, by the human. Decision 5 touches `kouneli-wire`, which needs an adversarial review.

## Consequences

- To fill a listener against newcomers, an attacker needs connections across as many networks as it has slots, and must keep all of them open.
- Validators that dial each other, or that list each other, keep their links while a public listener is under attack, and the node keeps room for them.
- Access codes make validators' private links work without a firewall, at the cost of a secret to share among operators.
- **What it doesn't do:** stop an attacker with addresses in many networks that behave like peers. Budgets bound what each can cost the node. Choosing peers well, by dialling known validators and listing them, is what keeps the ledger reachable.
