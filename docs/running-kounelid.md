# Running kounelid

`kounelid run` starts a node. Its settings are flags (decision register D34):

```
kounelid run --data DIR [--listen ADDR]... [--connect ADDR]... [--udp BIND,BROADCAST]... [--aspect NAME]...
         [--transport] [--no-prove-deliveries] [--no-links] [--kouneli-mode]
         [--inbound-messages N] [--inbound-bytes N] [--aspect-messages NAME=N]...
         [--rnode PORT --region REGION --frequency HZ --bandwidth HZ
          --spreading-factor SF --coding-rate 5-8 --tx-power DBM]
         [--gateway ADDR [--gateway-origin ORIGIN]... [--gateway-connections N]]
         [--interfaces N] [--listen-connections N] [--listen-per-address N] [--listen-per-site N]
         [--listen-peers FILE [--listen-kept N]]
```

## The data directory

`DIR` holds the node's keys file, `keys`: its identity, created on the first start (D10). It also holds `emission-time`, the time the node's announces last reserved, so they stay later than the last after a restart (D58).

- The directory must belong to the user `kounelid` runs as, and nobody else may write to it. Otherwise `kounelid` refuses to start.
- The keys file has mode 0600. `kounelid` refuses to start if anyone else can read or write it, or if it is a symlink.
- Back the file up if the node's identity must survive the machine. There is no command that exports it.

## Proving deliveries

The node signs a delivery proof for each single packet it hands to a stream, and sends it back to the sender (D47, D52). This is on by default (spec §12, D61); `--no-prove-deliveries` turns it off. Each proof costs the node a signature and about 83 bytes back, which matters on LoRa. `--prove-deliveries`, from when it was off by default, still parses and changes nothing.

- **Links:** the first message to a destination also opens a link to it, and later messages use the link (D31). `--no-links` turns that off: every message is then a single packet, settled by the recipient's proof, so it suits only recipients that prove deliveries. On LoRa a link's handshake is costly; the simulator's committee tests (D85, provisional) found a group send to 21 members took nearly three times the transmissions and over twice the airtime with links. Links other nodes open to this one are still accepted.
- **Proof form:** proofs are implicit, the signature alone, as the reference sends them.
- **Reading proofs:** whether or not the flag is set, the node reads proofs of the single packets it sent, in either form. `status` counts them as `deliveries_proven`: single packets this node sent whose delivery proofs verified. It shows this line whether or not the node relays.
- **Applications:** a send's `SendReceipt` reports `Delivered` when its proof arrives, or `Unconfirmed` if none comes within the proof wait (spec §12, D61).

## Kouneli mode

`--kouneli-mode` makes the node offer Kouneli mode's *groups* (ADR 0013, ADR 0016). It is off by default.

- **Announces:** every announce's app data opens with a 7-byte field saying what the node offers, and the node announces `ami.node`, its destination for messages between Kouneli nodes, every 6 hours. The reference takes both (`interop_kouneli_mode`).
- **Group keys:** the node exchanges a key with each member of each group defined at it whose node offers *groups* too.
- **Group sends:** a group send goes to the members an RNode reaches directly as one LoRa packet, which each proves in a slot of its own; the others, and any that miss it, get a copy.
- **Status:** `kouneli_mode groups` and `kouneli_node` with its destination while it's on, `kouneli_mode off` otherwise.

On LoRa, D95 has what group packets cost, including how long keys take and how many packets an hour members can prove.

## Inbound streams

Each aspect's stream holds received messages until an application takes them (spec §12, D8). When a stream is full, the lowest class goes first.

- `--inbound-messages N` sets how many messages each stream holds; 256 by default, which is also the most.
- `--aspect-messages NAME=N` sets one aspect's stream instead, and may be given for up to 64 aspects.
- `--inbound-bytes N` sets the bytes every stream holds between them; 8 MiB by default, which is also the most.

A value of 0, or above its maximum, is refused rather than lowered, so a mistake shows. A small `--inbound-bytes` is allowed, but a message larger than it never fits: with `--inbound-bytes 100`, nearly every message is dropped, and only the stream's dropped count shows it. A single packet carries at most 382 bytes, and a link message at most 407.

## An RNode

`--rnode PORT` opens a LoRa radio through RNode firmware on a serial port, such as `/dev/ttyUSB0` (D66, D67, D68). Its six settings must all be given with it; none has a default, because they decide what is legal to transmit:

| Flag | Value |
| --- | --- |
| `--region` | `eu868`, `us915` or `amateur` (see [Amateur use](#amateur-use)) |
| `--frequency` | The centre frequency in hertz, such as `869525000` |
| `--bandwidth` | The bandwidth in hertz: one of `7813`, `10417`, `15625`, `20834`, `31250`, `41667`, `62500`, `125000`, `250000` or `500000`, or within 1% of one, such as `7800` or `20800` |
| `--spreading-factor` | 7 to 12 |
| `--coding-rate` | The `x` in 4/x: 5 to 8 |
| `--tx-power` | Transmit power in whole dBm, as set on the device |

- **The region's rules (spec §7) are checked before anything starts.** A channel outside the region's band, one no rule covers (such as a US channel narrower than 500 kHz), or a transmit power above the limit stops `kounelid` with an error. The only power limit is 26 dBm, the most whole dBm under spec §7's 500 mW, for any channel that reaches into EU 869.4–869.65 MHz. Check the regulations where you transmit too: the values are marked for checking against current rules.
- **Airtime.** In `eu868`, every frame is charged to the duty-cycle limit (0.1% an hour in most of the band, 10% in 869.4–869.65 MHz), and a frame over it is dropped (D64). The limit is kept while the port is reopened, but starts afresh when `kounelid` restarts. `us915` at 500 kHz has no airtime limit in spec §7, and none is applied.
- **Amateur use needs the operator's callsign:** see [Amateur use](#amateur-use).
- **Transmit power** is otherwise unchecked: `us915` takes any whole dBm the flag allows.
- **Unplugged.** If the port can't be opened, or the device is unplugged, `kounelid` keeps trying, from a second apart up to a minute, and runs meanwhile. It says so once at start if the port doesn't exist; after that, a port that won't open is silent, so check the path if the interface doesn't appear.
- **The radio stays off for now.** `kounelid` finds and configures the device but never turns its radio on, until a real RNode has confirmed what the device does (ADR 0005). Nothing is transmitted.

## A KISS TNC

`--kiss PORT` opens a packet radio through a KISS TNC on a serial port, at the baud rate `--kiss-baud` gives (ADR 0015, D104). `--kiss-tcp IP:PORT` reaches a software TNC's KISS port on this host instead, such as `127.0.0.1:8001`. It takes an IP address, not a name, and one that isn't loopback is refused, since across a network nothing bounds when a frame reaches the radio (D103). The TNC must already be in KISS mode.

These must be given with either, since they decide what is legal to transmit:

| Flag | Value |
| --- | --- |
| `--kiss-baud` | The serial port's baud rate: 1200, 2400, 4800, 9600, 19200, 38400, 57600 or 115200 (serial only) |
| `--kiss-region` | `eu868`, `us915` or `amateur` (see [Amateur use](#amateur-use)) |
| `--kiss-frequency` | The channel's centre frequency in hertz |
| `--kiss-width` | The channel's width in hertz, such as `12500` or `25000` |
| `--kiss-bit-rate` | The radio's bit rate on air, such as `1200` or `9600` |
| `--kiss-tx-power` | The power set on the radio, in whole dBm. Kouneli can't set or read it, so this is a declaration, checked against the region |
| `--kiss-max-frame` | The longest packet the TNC takes in one frame. Kouneli doesn't split packets, so it must be at least 500 |

The TNC's own settings default to common packet radio values: `--kiss-tx-delay` 300 ms, `--kiss-persistence` 63, `--kiss-slot-time` 100 ms and `--kiss-tx-tail` 30 ms. `--kiss-flow-control` turns on READY flow control, which few TNCs besides the reference's know (D101).

- **The region's rules are checked before anything starts,** as for an RNode. A channel no row of spec §7 covers is refused: many narrowband radios fit none yet.
- **Airtime,** once transmission is on, is charged for each frame at the bit rate, with room for the TNC's framing, TX delay and tail, and its channel access (D102, D103). Already now, a persistence and slot time that could hold a frame over 10 s on a clear channel are refused.
- **Nothing is transmitted or received for now.** `kounelid` opens the TNC and sets it up, but until the regulations are settled (Phase 3 item 8, D104) every packet to send is refused and every packet received is dropped, as the RNode's radio stays off. So no path is learned over a TNC the node can't send on. `kounelid status` doesn't show these counts yet.
- **Unplugged or disconnected,** the TNC is opened again, from a second apart up to a minute, as an RNode is, and `kounelid` says once at start if a serial port doesn't exist yet. An RNode and a KISS TNC can't be given the same port.

## Amateur use

A radio in the `amateur` region must identify the station with the operator's callsign (spec §7, ADR 0015, D111):

| Flag | Value |
| --- | --- |
| `--callsign` | The operator's callsign: 3 to 15 ASCII letters, digits, slashes or dashes, with a letter and a digit, such as `M0ABC` or `M0ABC/P` |
| `--identify-every` | Minutes between identifications while transmitting: 1 to 10, and 10 unless given |

- **One callsign for the station.** It goes to every radio in the `amateur` region, the RNode and the KISS TNC alike. A radio in another region takes none, and a callsign with no amateur radio to take it is refused, as is `--identify-every` without a callsign. An amateur radio without a callsign stops `kounelid` with an error.
- **When it identifies:** before the radio's first transmission, every interval while it keeps transmitting, and when `kounelid` stops after the radio transmitted. A station that has gone quiet stops identifying until it transmits again. The identification is the callsign, padded with zeros to 15 bytes, which other Reticulum stations drop.
- **Slow settings** need a longer interval: one too short to hold an identification and the longest packet after it is refused. At SF12 and 7.8 kHz, a whole packet takes minutes on air, so a minute is refused and ten minutes is taken.
- **Nothing encrypted** goes over an amateur channel (CRYPTO-1): only announces and plain packets, and the node's own sends to destinations through it fail as not permitted (D65).
- **Nothing is transmitted yet,** in amateur use as in any other: the RNode's radio stays off, and the KISS TNC is held both ways. The identifications go to the device like any packet. Check the regulations where you transmit: spec §7's amateur rule is marked for checking against them.

## Relaying for others

`--transport` makes the node a relay (D39, D40). Without one, nodes reach only their neighbours.

- **What it relays:** other nodes' announces, and single packets addressed through it. Without the flag, a node does neither.
- **Its transport ID** is its identity hash, so peers see which node relays for them.
- **Bandwidth:** a relay spends its own bandwidth on others' traffic. Relayed announces get 2% of each interface's bitrate. Forwarded packets queue in `bulk`, behind the node's own traffic of every other class. They can fill the node's own `bulk` queue towards a busy interface.
- **Budget:** each neighbour may push at most 100 packets a second through the relay, or 1,000 on an interface of 1 Mbit/s or more, and the node takes at most 4,000 a second over all such interfaces (D147). That budget also covers packets sent to the node itself. A tenth of it is kept for each flow's first packets in a second, so one busy flow gets at most 90, or 900 on a fast interface (D146).
- **Links across relays:** a relay carries links between its interfaces once the destination's proof verifies, at most 64 per neighbour and 1,024 in all (D42). It doesn't carry a link whose two sides would be the same interface, such as a single radio.
- **Path requests:** a relay answers a neighbour's path request for a destination it has a path to, at most once a minute per destination on each interface, within the 2% announce share and a quarter of the relay queue (D45). It doesn't answer back out the interface the path itself uses. A request for a destination it has no path to is passed on to its other interfaces, at most 30 a minute from each neighbour and 120 in all, and answered once the path comes, within 15 seconds (D46). A relay with a single radio neither answers nor passes on yet.
- **Delivery proofs:** a relay passes a delivery proof back toward the sender only once it verifies against the destination's identity, within the neighbour's budget. It remembers each packet it forwarded for 60 seconds so a proof can find its way back: at most 256 that arrived on each interface and 4,096 in all (D48). Neighbours on one shared interface, such as a radio, share its 256. It does this whether or not it proves deliveries itself.
- **In `status`:**
  - `transport on`;
  - `forwarded_remembered`: the forwarded packets it remembers, at most 16,384. This is not a running total;
  - `relays_waiting`: the relayed announces queued.

## A browser gateway

`--gateway ADDR` lets browsers reach the node: each page runs a node of its own and connects to this one over a WebSocket, one packet a binary message (spec §7, ADR 0014, D116).

- **It relays,** so it needs `--transport`. Browsers reach the zone through it, and the zone reaches them.
- **TLS is in front of it.** A page served over HTTPS must use `wss://`, which your web server or reverse proxy terminates and passes on to `ADDR`. Keep `ADDR` on `127.0.0.1` behind it.
- **Whose pages may connect:** each `--gateway-origin`, such as `https://zone.example`, at most 16. With none, only pages on this machine (`localhost`, `127.0.0.1`, `[::1]`). This protects visitors: another site can't use their browser to reach the gateway. It authenticates no one, since a program that isn't a browser can claim any origin.
- **Connections:** at most `--gateway-connections`, 16 unless given and at most 32. One more is closed at once. Behind a proxy every connection comes from the proxy, so limit clients there if you need to.
- **Shared budgets:** besides each connection's own, all of them together get two peers' worth of announce checks, proof checks, checks on their links with the node, and new destinations, so a crowd of browsers can't take what the node's peers need (D117).
- **Keeping connections open:** the gateway pings every 30 seconds, and closes a connection that sends no valid packet and answers no ping for 10 minutes, or doesn't read for 30 seconds while there is traffic for it. A request must upgrade within 10 seconds.
- **Browsers' announces stay off radios:** they're relayed onto the node's IP interfaces only, as radio airtime is scarce. A radio node reaches a browser by asking for its path (D135).
- **Not yet: a page that uses it.** The browser's node, `kouneli-wasm`, runs from Rust compiled to WebAssembly (D139), and `kouneli-js` gives it to JavaScript (D140). There is no npm package or example page yet.

## Talking to a running daemon

A running daemon listens on `DIR/control/socket`. Only its own user can reach it: the `control` directory has mode 0700, the socket 0600, and the daemon checks each client's user (D36).

```
kounelid status --data DIR
kounelid send --data DIR --to DESTINATION [--class CLASS] TEXT
kounelid subscribe --data DIR --aspect NAME
```

- `status` prints the node's identity, interfaces, listeners, links, whether it relays, and counters.
- `send` sends `TEXT` to a destination, given as 32 hex digits, in a class: `control`, `consensus`, `payment`, `sync` or `bulk` (the default).
- `subscribe` prints each message to the aspect as it arrives: its class, then `text "…"` with control characters escaped, or `hex …`. Payloads come from anyone who knows the destination, so treat them as untrusted. Subscribers to one aspect share its messages.
- `send` takes text after `--` if it starts with `--`.

A second daemon on the same directory refuses to start while the first is running; it holds a lock in `DIR/control`. Keep `DIR` short: the socket's whole path must fit in 103 bytes.

## Exposure

- Nothing listens unless `--listen` or `--gateway` is given, and only on the addresses given (D12). Each `--listen` holds at most 16 connections: 4 from any one IPv4 address or IPv6 /64, and 8 from any one IPv6 /48 (D119). One past the address or site limit is closed at once. A full listener closes the newest connection of its most crowded network group (IPv4 /16, IPv6 /32) for a newcomer whose group, with it, would hold fewer than that group holds now, and otherwise closes the newcomer (D122), so filling it takes connections from many networks. `--listen-connections`, `--listen-per-address` and `--listen-per-site` change those limits for every `--listen`, from 1 to 256 each (D121); they need a `--listen`. Anyone who can reach a listener can join. `kounelid` has no flag for access codes yet, so firewall listeners to the networks you mean. Access codes don't suit a browser gateway, whose pages are public (ADR 0014).
- `--listen-peers FILE` names peers every `--listen` keeps room for, such as other validators (D128, D129). Their connections are never closed to make room for others. `--listen-kept N` keeps N of each listener's connections, up to `--listen-connections`, for them alone; with all of them kept, a listener takes listed peers only. The file lists one address block per line, such as `203.0.113.0/24` or `2001:db8:7::/48`, or a single address, with `#` comments, at most 256 blocks. An address with bits set past its prefix, such as `10.0.0.1/8`, is refused as a likely typo. Behind a proxy or port forwarder every peer has the proxy's address, so the list protects nothing there, and listing a cloud provider's range gives its other tenants the room too. The file is read at start. Listed peers are still held to `--listen-per-address` and `--listen-per-site`, so validators behind one NAT share 4 connections by default.
- Every connection a listener or the gateway accepts takes one of the interfaces the node tracks, 64 unless `--interfaces` (1 to 256) sets another number, as does each interface `kounelid` opens itself: each `--connect`, `--udp`, the RNode and the KISS TNC. `kounelid run` refuses a configuration whose listeners and gateway, full, would leave its own interfaces no room, so an attacker filling them can't shut out a redial (D120). Four listeners fill 64; to add a `--connect`, give `--interfaces 65` or more, or a smaller `--listen-connections`.
- A UDP interface binds every network interface on its port, so it can hear broadcasts (D28). Firewall that port too.

## Keep secrets out of dumps and swap

Some of Kouneli's crypto libraries leave copies of secret material in freed memory (D35). The node's keys also stay in memory while it runs. Keep both off disk:

- Disable core dumps for the process, for example `LimitCORE=0` in a systemd unit, or `ulimit -c 0`.
- Keep its memory out of swap, for example `MemorySwapMax=0` in a systemd unit, or run without swap or with encrypted swap.

## Stopping

`kounelid` keeps nothing that a stop would lose, so stopping it is safe. Stop it with SIGINT (Ctrl-C) or SIGTERM, as `kill` and systemd send (D111):

- **The first** stops the node, then waits for its radios to stop. A radio that transmitted since it last identified the station first identifies it, once its last frame is off the air. On the slowest LoRa settings that can take minutes; `kounelid` says when it is waiting.
- **A second** ends the process at once, with exit code 128 plus the signal's number, without waiting for the identification.

SIGKILL, or any other signal, ends it at once too, with no identification.
