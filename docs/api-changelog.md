# Changes for applications

What changed in the public API (spec §12), in the vectors (`spec/vectors/`), and in the other Kouneli items an application such as Ithrane links in (`kouneli-runner`, `kouneli-iface`, `kouneli-wire`, `kouneli-types::limits`), between the commits an application pins. Newest first. An application pins Kouneli by commit; each section names the commit to move to.

## `v0.1.0-alpha.1`, since the rename

Station identification on amateur channels (D106, D108, D110), the radio rules moved to a crate of their own (D109), `kounelid` taking a callsign and stopping cleanly (D111), the browser gateway's first parts (D113 to D117), TCP listeners counting IPv6 peers by block (D119), `kounelid` keeping room for its own interfaces (D120), flags for the listeners' limits (D121), full listeners evicting from their most crowded network group (D122), slots kept for listed peers (D128) and `kounelid`'s flags for them (D129), applications setting the data their announces carry (D124), hearing others' announces (D125), announcing a change at once (D126), and both through the bindings (D127). Move to the tag `v0.1.0-alpha.1`, the first release (D143). No packet's layout changed, though announces may now carry an application's data. §12 gained ADR 0018's API (D123): all of it is built. The vectors gain `announce-data.toml`, with three new steps: `set_announce_data`, `announces` and `expect_announces`. The gateway's WebSocket carries the same packets, one a binary message.

### What breaks the build

- **`Network` has a new method, `set_announce_data`** (spec §12, D124), with no default. A type of your own that implements `Network`, such as a test double, needs it; return `Err(AnnounceDataError::Unsupported)` if it carries none. `AnnounceDataError` is new, in `kouneli-types` and re-exported from `kouneli-core`.
- **`Network` has another new method, `announces`** (spec §12, D125), with no default either. A type of your own that implements `Network` needs it; return `Err(AnnounceDataError::Unsupported)` if it hears none.
- **`AdmissionConfig` has four new fields,** `verify_gateway`, `verify_proofs_gateway`, `verify_own_links_gateway` and `new_paths_gateway`: the browser gateway's shared budgets (D117). A literal that lists every field needs them; one ending in `..AdmissionConfig::default()` doesn't.
- **`RunConfig` has new fields, `interfaces` (D120) and `listen_config` (D121).** A literal that lists every field needs them; one ending in `..RunConfig::default()` doesn't.
- **`RunConfig::rnode` is boxed,** `Option<Box<(PathBuf, RnodeConfig)>>`, as `kiss` and `gateway` are, so a command stays small (D121). Read it with `as_deref()`.
- **`ArgsError` has a new variant, `Interfaces`** (D120). It is `#[non_exhaustive]`, so a `match` on it already has a wildcard arm.
- **`TcpConfig` is no longer `Copy`,** and has two new fields, `peers` and `kept_slots` (D128). Clone it where you reuse it. A literal that lists every field needs the new ones; one ending in `..TcpConfig::default()` doesn't.
- **`kounelid`'s `RunConfig::listen_config` is boxed,** `Box<TcpConfig>` (D128).
- **`TcpConfig` has a new field, `max_per_site`:** connections an acceptor holds from one IPv6 /48, 8 by default (D119). A literal that lists every field needs it; one ending in `..TcpConfig::default()` doesn't.
- **`KissConfig` has a new field, `identification`:** the operator's callsign and how often to identify. Give `None` off amateur channels; a callsign elsewhere is refused (`KissConfigError::CallsignOutsideAmateur`).
- **An RNode's transmit gate is `config.gate()`,** where it was `TransmitGate::new(&config)`.
- **`RnodeConfig` has a new field, `identification`,** as `KissConfig` does. Give `None` off amateur channels.
- **`ConfigError` has three new variants:** `Amateur`, `CallsignOutsideAmateur` and `IntervalTooShort`. A `match` on it needs arms for them.

### What changes at run time

- **An interface that opens may get the announce signed last rather than a fresh one** (D133): once interfaces opening have signed `OPEN_ANNOUNCE_BURST` (60, new in `kouneli-node`) fresh announces at once, they sign one a second, as when peers connect and leave many times a second. Otherwise nothing changes.
- **A TCP connection with an access code drops frames unchecked once its codes keep failing** (D134): past `FAILED_CODES_BURST` (4, new in `kouneli-iface`) frames whose code fails, then one a second. They are counted in `refused_access`. A peer whose codes check is never held back, since only codes that fail spend the budget.
- **A gateway no longer relays browsers' announces onto radios** (D135). The runner marks RNode, KISS and Bluetooth interfaces as radios as it opens them. An announce a browser sent first still reaches radios once a copy arrives from outside the gateway.
- **A copy sent first as a path response, or at 128 hops, no longer stops an announce at a transport node** (D136). The node relays the first broadcast copy of the same announce that follows, once. An end node relays nothing for a browser's announce, even if it was a gateway that relayed when the announce arrived.
- **A message dropped as it arrives is no longer reported `Delivered`** (D138). A node whose stream is full, or that has no stream for the aspect, doesn't prove a single or group packet it drops, and refuses a transfer, so the sender's receipt reads `Unconfirmed`, or a held message is tried again. Messages over a link, held ones included, are still acknowledged.
- **`Inboxes::deliver` returns whether the message was queued** (D138), where it returned whether a stream existed. A test backend that proves or acknowledges on it now does so only for messages the stream took; one that reads `false` as no such destination now sees it for a full stream too.
- **Announces may carry an application's data after Kouneli mode's field** (D124). A node that sets none announces as before. `kouneli_mode::after_field` gives what follows the field, and `opens_with_field` says whether data would be taken for it. `ANNOUNCE_DATA_MAX` (256) and `ANNOUNCE_DATA_ASPECTS_MAX` (16) are in `kouneli_types::limits`.
- **`announces(&aspect)` gives a stream of the announces other nodes make for the aspect** (D125): `Announces`, with `try_recv`, `recv`, `len`, `is_empty` and `dropped`, yielding `HeardAnnounce { destination, identity, emission_time, data }`, both new in `kouneli-core`. Each is later than the last delivered for its destination, even when routing refused it for its rate. `ANNOUNCE_STREAM_CAPACITY` (256), `ANNOUNCE_STREAMS_MAX` (16) and `ANNOUNCE_DESTINATIONS_REMEMBERED` (4,096) are in `kouneli_types::limits`. A backend of your own hands announces over with `Inboxes::hear_announce` and says so with `Backend::hears_announces`, which is `Unsupported` by default.
- **A change to announce data goes out at once** (D126) on every interface, within the node's pace of 5 fresh announces at once, then one a minute. Every announce the node signs takes from that pace. `Engine::set_announce_data` takes the time, as `register` does.
- **An amateur RNode with no callsign is refused** (`ConfigError::Amateur`), where it was taken. With one, it identifies before its first packet, on the interval while it sends, and as it stops.
- **`kounelid run` refuses a configuration whose accepted connections could fill the interface table** (`ArgsError::Interfaces`, D120): every listener and the gateway full, plus each `--connect`, `--udp` and radio, past the table. Four `--listen` fill the default 64. `--interfaces N` sets the table's size.
- **A TCP listener counts an IPv6 peer by its /64 block,** for `max_per_address`, where it counted each address, and holds at most `max_per_site` from one /48 (D119). An IPv4-mapped address counts as its IPv4 address. IPv4 peers are counted as before.
- **A TCP listener can keep slots for listed peers** (D128). `TcpConfig::kept_slots` of `max_connections` are for addresses in `TcpConfig::peers`, which others never take, and a listed peer's connection is never evicted. An unlisted newcomer evicts as D122 says once the slots not kept are full, and a listed one counts as a group of its own. By default no slot is kept and the list is empty, so listeners behave as before.
- **A full TCP listener evicts rather than refuses** (D122). When only `max_connections` is reached, it closes the newest connection of its most crowded network group, an IPv4 /16 or IPv6 /32, and takes the newcomer, if the newcomer's group, with it, would hold fewer than that group holds now. Otherwise the newcomer is closed, as before. The evicted connection's interface ends as if its peer had closed. `max_per_address` and `max_per_site` still refuse before any eviction.
- **A radio's driver identifying as it stops outlives its interface,** for as long as the last frame it sent is on air. An application that wants that identification sent waits for it before the process exits (D111):
  - `Node::radios_stopped()`, after `Node::shutdown()`, waits until no radio driver the node opened is running, and `Node::radios_running()` counts them;
  - for an `Rnode` or `Kiss` used without the runner, `drivers()` gives a `kouneli_iface::Drivers`, whose `running()` counts its drivers still running.
- **`kounelid run` takes amateur radios with `--callsign`** (and `--identify-every`), where it refused them, and stops cleanly on SIGINT or SIGTERM, waiting for its radios. `daemon::run` takes the future that stops it, and returns `Ok(())` once stopped; `RunError::Amateur` and `ArgsError::Amateur` are gone.

### What's new

- **Chunked transfers** (spec §12, D137): `Network::send_transfer(to, class, payload, urgency)` sends up to `TRANSFER_PAYLOAD_MAX` (8 MiB less one byte, new in `kouneli-types::limits`) over a link, and the destination's stream receives it whole as one message. `Urgency` (`Normal` or `Necessary`) is new in `kouneli-types`, re-exported from `kouneli-core`; interfaces under 1 Mbit/s carry only `Necessary` transfers. The method has a default body returning `Unsupported`, so a type of your own that implements `Network` builds unchanged. `Backend` gains `send_transfer` with the same default. **`kouneli-node`:** `Engine::send_transfer`, `transfers_sending`, `transfers_receiving` and `LOW_BANDWIDTH_BPS`. **`kouneli-link`:** `LinkTable::send_tagged`. **`kouneli-transfer`:** a received frame, 0x05 (`Frame::Received`, `Delivered::Received`).
- **`kouneli-wasm`,** the browser node, for Rust compiled to WebAssembly (ADR 0014, D139): `BrowserNode` (`start`, `connect`, `connection`, `is_connected`, `register`, `network`, `knows_path`, `traffic`, `connection_losses`, `packets_dropped`, `shutdown`), `BrowserNetwork`, `ConnectionState`, `StartError` and `ConnectError`. Only `BrowserNetwork` exists natively. With the `pipe` feature, for tests only, `BrowserNode::join`. Kept identities (D141): `BrowserNode::start_kept`, `emission_writes_failed` and `storage_persisted`, `NAME_MAX`, and the `StartError` variants `Name`, `NoStorage`, `Held`, `Storage` and `Malformed`.
- **`kouneli-js`,** the browser node for JavaScript (D140): `KouneliNode`, `KouneliNetwork`, `KouneliReceipt`, `KouneliGroupReceipt`, `KouneliInbound` and `KouneliAnnounces`, with promises for sends, `recv` and `delivered`, and errors with a `kind` as the API vectors write them. Kept identities (D141): `KouneliNode.startKept`, `storagePersisted`, `emissionWritesFailed` in `status()`, and the kinds `invalid_name`, `no_storage`, `held`, `storage` and `malformed`.
- **`kouneli-ws`,** the browser gateway's WebSocket listener (ADR 0014, D113 to D115): `listen_ws`, `WsAcceptor`, `WsConfig` and `Origins`.
- **`kouneli-iface`:** `InterfaceKind::WebSocket`, and `Interface::driven` with a public `Uplink` for a driver outside the crate (D115). `InterfaceKind` is `#[non_exhaustive]`, so a `match` on it already has a wildcard arm.
- **`kouneli-runner`:** `Node::accept_from`, which hands the node each interface another listener accepts, as `Node::listen` does with TCP (D116). The runner marks `InterfaceKind::WebSocket` interfaces as the gateway's (D117).
- **`kouneli-route` and `kouneli-node`:** `Router::mark_gateway` and `is_gateway`, and `Engine::mark_gateway` and `is_gateway` (D117).
- **`kouneli-route` and `kouneli-node`:** `Router::mark_radio` and `is_radio`, and `Engine::mark_radio` and `is_radio` (D135). **`kouneli-iface`:** `InterfaceKind::is_radio`.
- **`kouneli-iface`:** access codes on TCP and UDP (D132): `Access`, `ACCESS_CODE_LEN_IP` (16), `TcpConfig::access`, `open_udp_with`, `IfaceError::Flagged`, and `InterfaceStats::refused_access`. `TcpConfig` and `InterfaceStats` literals that list every field need the new ones; `IfaceError` is `#[non_exhaustive]`. Every interface now drops a received frame that has the access code flag unless it has a code to open it with, and counts it.
- **`kouneli-wire`:** interface access codes compatible with the reference's (D131). `AccessCode::new(network_name, passphrase, len)`, with `seal` and `open`; `AccessCodeError` and `AccessError`, both `#[non_exhaustive]`; `ACCESS_CODE_MAX` (64) and `ACCESS_FLAG`. TCP and UDP interfaces use them (D132).
- **`kouneli-iface`:** `PeerList`, parsed from text with `PeerList::parse`, with `contains`, `len` and `is_empty`; `PeerListError`; and `PEERS_MAX` (256) (D128).
- **`kouneli-runner`:** `NodeOptions::max_interfaces`, how many interfaces the node tracks, 64 by default; `kouneli-node` re-exports `INTERFACES_MAX`, routing's limit of 256 (D120).
- **`kounelid run --interfaces N`** and `kounelid::interface_args::needed`, the most interfaces a configuration could have open (D120).
- **`kounelid run --listen-peers FILE` and `--listen-kept N`,** the listeners' peer list and kept slots (D129), with `ArgsError::PeerList` and `listen_args::{PEERS, KEPT, PEERS_FILE_MAX}`. `ArgsError` is `#[non_exhaustive]`, so a `match` on it already has a wildcard arm.
- **`kounelid run --listen-connections N`, `--listen-per-address N` and `--listen-per-site N`,** each listener's limits, and the module `kounelid::listen_args` naming them (D121).
- **`kounelid run --gateway`,** with `--gateway-origin` and `--gateway-connections` (D116), and `ArgsError::Origins`.
- **Kotlin:** `KouneliNetwork.setAnnounceData` and `announces`, the stream `KouneliAnnounces` of `KouneliHeardAnnounce` records, and the error `KouneliAnnounceDataException` (D127). `android/vectors` runs the three new steps.

### What doesn't change

- **`kouneli_iface::radio`** still names everything it did. It is now the crate `kouneli-radio`, re-exported there.
- **Licence-free KISS and RNode setups** behave as before.

## The rename to Kouneli

Ami is now Kouneli (D105). The commit to move to is named once this change merges; an application pinned to `4d84530` applies this section and the one below it. Nothing on the wire changed, so nodes before and after the rename work together. But every build that names a crate, type or flag must follow.

### What breaks the build

- **Crates:** `ami-*` are now `kouneli-*`: `kouneli-core`, `kouneli-runner`, `kouneli-iface` and the rest. In Rust, `ami_core::…` is `kouneli_core::…`. The git dependency is the same repository, under its new name once the human renames it (GitHub redirects the old URL meanwhile).
- **Types:** the FFI's `Ami…` types are `Kouneli…`, such as `KouneliNode`, `KouneliOptions` and `KouneliError`. In Kotlin, the package is `kouneli.android`, and the generated bindings' module follows the crate (`kouneli_ffi`).
- **Ami mode is Kouneli mode:** `NodeOptions::kouneli_mode`, `KouneliOptions.kouneliMode`, `NodeThread::offers_kouneli_mode`, and `kounelid run --kouneli-mode`.
- **The daemon is `kounelid`:** its flags are unchanged otherwise, and so is its data directory.

### What doesn't change

- **The wire:** the `ami.node` destination and the group domains `ami.group`, `ami.group.key` and `ami.group.accepted`, and so every destination hash, group id and signature.
- **Data:** a daemon's data directory (`keys`, `emission-time`, `control/socket`), and the Android library's `ami` directory, so phones keep their identity.

### For Ithrane

Re-pin to the merge commit. Rename the dependencies in `Cargo.toml` (`ami-core` to `kouneli-core`, and so on). Then rename the paths in the code, `ami_core::` to `kouneli_core::`, and any use of Ami mode. The protocol is unchanged, so Ithrane nodes on the old pin and the new still talk.


## Since `4d84530`

A single packet's proof wait on LoRa (D97), `kounelid` refusing amateur use (ADR 0015), `kouneli-iface`'s radio parts made radio-neutral (D99), and a KISS TNC's session, driver and opening, with nothing transmitted yet (D102 to D104). The commit to move to is named once this change merges. Nothing breaks the build, and §12 and the vectors are unchanged.

- **On a LoRa radio with air timing (D90), a single packet's proof wait counts from when the radio reports it ended on the air,** and from each later frame of the node's own there while the wait runs: a member can't send its proof while the sender is still transmitting. Elsewhere it still counts from when the packet leaves the queue (D61).
- **The bound:** a queue wait (60 s) and the proof wait after the packet was handed to the radio, 70 s by default. A packet the radio never reports sent, such as one its airtime limit refused, stays `Pending` until then, unless the interface closes first, when its wait counts from the handover again.
- **The proof wait for copies is shorter.** At SF10 in the simulator, the default 10 s covers copies to 7 members, 30 s to 13, and 60 s to 20, where 120 s was needed before (D95).
- **Proofs of copies sent together can collide,** as every member proves once the copies end, and a proof isn't sent again. Some receipts end `Unconfirmed` for messages that arrived: up to half at 20 members in the simulator.
- **`kounelid run --region amateur` is refused,** while parsing and again in `daemon::start`, until a radio can identify its station with a callsign (spec §7). `kouneli-iface` keeps the amateur region, and the radio is off either way (D69).
- **`kouneli-iface`, additions only (D99).** Every `rnode` path still resolves.
  - `radio::ChannelSpan` (a channel's centre and width in hertz); `Region::rules` takes it or a `Channel`.
  - `radio::BitRateAirtime`, `radio::AirtimeModel` and `radio::HostLink`; `radio::TransmitGate::with` builds a gate from a region's rules, an airtime model and a host link. `TransmitGate`, `Refusal`, `Slot`, `MAX_BACKLOG`, `PART_HEADER_ALLOWANCE` and `packet_airtime` are also in `radio` now.
  - `serial::open_port_at(path, baud)` and `serial::BAUD_RATES`, with the `serial` feature; `rnode::open_port` is the same port at 115,200 baud.
- **`kouneli-iface::kiss`, new (D102):** a KISS TNC's session with no I/O.
  - `KissConfig`, `TncSettings` and `KissConfigError`;
  - `KissSession`, with `KissOutput`, `KissStats` and `KissSendError`;
  - `OPEN_DELAY`, `READY_TIMEOUT`, `FRAME_OVERHEAD_BYTES` and `STUFFING_PERCENT`.
- **The KISS driver (D103):**
  - `kiss::Kiss` and `KissLink`;
  - `kiss::channel_access`, `CHANNEL_ACCESS_BASE` and `CHANNEL_ACCESS_MAX`, and `KissConfigError::ChannelAccess`;
  - `kiss::connect_tnc`, for a software TNC on this host, and `TCP_LINK_BAUD`;
  - `InterfaceKind::Kiss`. `InterfaceKind` is `#[non_exhaustive]`, so this breaks no build.
- **Opening a KISS TNC (D104):**
  - `kouneli_runner::KissPort`, `KissPort::check`, `KissOpenError` and `Node::open_kiss`;
  - `kounelid run --kiss` or `--kiss-tcp` with its flags (`running-kounelid.md`).
  - **Nothing is transmitted yet,** and nothing received is used. Until item 8 settles the regulations, a KISS interface is held both ways: every packet to send is counted as refused by the radio, every packet received is counted as dropped, and the TNC is only set up.

## From `fe86421` to `4d84530`

`4d84530` is the merge of PR 149: group delivery's stage 2 (ADR 0016, D87 to D96), the option that turns it on, and the spec as built. An application pinned to `fcd8657`, as Ithrane is, applies this section and the three below it.

The spec's §11 now gives the group packet's and group proof's layouts, and the invariants gain GROUP-2 to GROUP-5. Neither changes what an application calls.

### What breaks the build

- **Nothing in Kotlin or in `kouneli-runner`.**
  - `NodeOptions` is `#[non_exhaustive]`, so its new field breaks no one.
  - The Kotlin `KouneliOptions` and `KouneliNodeStatus` each gain `kouneliMode`, with a default of `false`, so code that builds either without it is unchanged.
  - §12 and the vectors are unchanged.
- **Rust code that builds `kouneli_ffi::KouneliOptions` with a struct literal** must add `kouneli_mode`, or use `..` from another value.

### What's new

- **Kouneli mode's *groups*,** off by default:
  - `NodeOptions::kouneli_mode(true)` in `kouneli-runner`;
  - `KouneliOptions.kouneliMode` in Kotlin;
  - `kounelid run --kouneli-mode`.

  `NodeThread::offers_kouneli_mode` and `KouneliNodeStatus.kouneliMode` say whether it's on, and `kounelid status` shows `kouneli_mode` and `kouneli_node`.
- **At a node with it on:**
  - announces open with a 7-byte field saying what the node offers;
  - the node announces `ami.node` on the first interface to open, then every 6 hours on all of them; peers on its other interfaces find it by path request until then;
  - it exchanges a key with each member of each group defined at it whose node offers *groups* too.
- **A group send on LoRa:**
  - **One packet:** members an RNode reaches directly, and whose keys are exchanged, get one packet. Each proves it in a slot of its own. A member that misses its slot gets a copy, which settles its receipt.
  - **Copies:** everyone else gets a copy, as before.
  - **The API:** `send_group` and `GroupReceipt` are the same either way.
  - **Proofs:** members prove group packets even with `prove_deliveries(false)` (ADR 0016).
- **`kouneli-iface`:**
  - `Interface::sent` and `try_sent` report when each frame an RNode sent ended on the air;
  - `rnode::start_delay` and `LISTEN_BACKOFF_MAX` give an RNode's timing.

### Before turning Kouneli mode on

From the simulator's committees (D95; *simulated, provisional* until real radios are measured) and the interop rig (`interop_kouneli_mode`):

- **Every committee node turns it on,** or its members get copies as before. Nodes that don't offer it, Kouneli or reference, take the field and `ami.node`'s announce as ordinary announces, and ignore group packets. The interop tests check this against the reference.
- **Keys take time.**
  - **The first key:** a node sends each member's first key at a random time within 10 minutes (D88).
  - **On a busy channel:** a committee of 21 at SF10 took 3 to 4 hours to exchange every key. Until then, sends go partly or wholly as copies.
- **The proof wait must allow for copies.** A copy's wait counts from when the copy is handed to the radio, and copies to several members are handed over together, so the last copy's wait must cover every copy ahead of it on the air.
  - At SF10 each copy is 4.3 s on the air, so copies to 20 members take about 87 s.
  - The simulator's committees used 120 s, as D85 measured.
- **Timeouts for a send must allow the deadline and a copy.** The deadline counts from the end of the packet: about 22 s at SF10 with 20 members, and 6 s at SF7. A missed member's copy then takes 4.3 s on the air at SF10, plus its proof.
- **Members can prove only so many packets an hour,** from every sender together.
  - **The budget:** a quarter of the region's hourly airtime allowance, or 9 s where the region sets no limit (D90, D92). At 1% that is also 9 s; at 0.1%, 0.9 s.
  - **At 9 s an hour:** about 10 proofs at SF10 and 58 at SF7. Past that, members get copies, and their keys are sent again, which costs more than stage 1.
- **Regions:** where a region's airtime limit can't pay for one proof, as at 0.1% from SF10 up, an interface carries no group packets and every member gets a copy (D90).

## From `011926f` to `fe86421`

`fe86421` is the merge of PR 134. An application pinned to `fcd8657`, as Ithrane is, applies this section and the two below it.

### What breaks the build

- **Nothing.** `NodeOptions` is `#[non_exhaustive]`, so its new field breaks no one, and the Kotlin record's new field has a default. Nothing else an application links changed.

### What's new

- **Applications can turn links off** (D85):
  - `NodeOptions::open_links(false)` in `kouneli-runner`;
  - `KouneliOptions.openLinks` in Kotlin, which defaults to `true`, so `KouneliOptions()` is unchanged;
  - `kounelid run --no-links`.

  On by default, as before. Off, every message is a single packet, settled only by the recipient's delivery proof.

### Before turning links off

- **Recipients must prove deliveries.** With links off, a message's receipt is settled only by the recipient's proof. A recipient running `prove_deliveries(false)` never sends one, so every receipt for it ends `Unconfirmed`, and a held send to it is retried up to 16 times. Ithrane's `kz-net` sets `prove_deliveries(false)` today. So either turn proofs on at every node, or rely on Ithrane's own confirmations rather than Kouneli's receipts, and don't hold sends.
- **`link_quality` reports nothing** with links off, since the node opens no links to report on.
- **A longer proof wait** (`NodeOptions::proof_wait`) still applies on LoRa: under load, proofs came after the default 10 s in the simulator's tests.

## From `fc30185` to `011926f`

`011926f` is the merge of PR 132 (links left open when a path moves, D86). An application pinned to `fcd8657`, as Ithrane is, applies this section and the one below it.

### What breaks the build

- **Nothing in Rust.** No public signature changed in `kouneli-types`, `kouneli-core` or `kouneli-wire`, and the vectors are unchanged.
- **Kotlin:** `KouneliError.DataDirectory`'s `reason` is now the error's message, such as "someone else can write to the data directory", instead of a `Debug` form such as "keys: DirectoryExposed". Code that matched on the old text needs changing.

### What behaves differently

- **A later announce replaces a path, whatever its hops** (D83). A destination that moved is followed at its next announce, and relays pass that announce on, where before its old path held for up to 7 days. Copies of the announce over fewer hops then shorten the path. A route is still never taken by an announce made no later than the current one's (ROUTE-2), nor by an interface that refuses encryption while one that allows it carries the path (D74).
- **A link whose path moves is left open** (D86). The message goes as a single packet on the new path, with its own delivery proof, and no new link starts while the old one is open. A path that comes back finds the link still up; a link on a route the path left closes once idle, after 6 minutes, and the next send starts one on the new path. A message already waiting on the link keeps its retries there.
- **`link_quality` reports a link only while it is on its destination's path** (D86). Right after a destination moves it returns `None`, where before it returned the old route's round trip until the next send closed that link.

### What's new

- **Startup errors are ordinary errors.**
  - `KeysError` and `EmissionError` (`kouneli-runner`) and `NodeError` (`kouneli-node`) implement `Display` and `std::error::Error`, so `?` converts them into `Box<dyn Error>`, and each prints what's wrong.
  - `NodeThread::start`'s `io::Error` wraps the `NodeError` itself, so `get_ref` and `downcast_ref` recover it.
- **`kouneli-iface::rnode::packet_airtime`:** a packet's time on air as an RNode sends it, in parts of at most one LoRa packet. The RNode driver uses it, and so does the simulator.
- **A guide for applications:** `docs/using-kouneli.md`, with `crates/kouneli-runner/examples/two_nodes.rs`, which `cargo test` runs.

### For LoRa

The simulator's committee tests (D85; *simulated, provisional* until real radios are measured) suggest settings for an application sending to many nodes over LoRa:

- **A longer proof wait** (`NodeOptions::proof_wait`). Under load, proofs arrived after the default 10 s, so receipts came back `Unconfirmed` for messages that had arrived.
- **Links off.** A group send to 21 members at SF7 took about 57 transmissions and 10 s of airtime with links, against 20 and 4.5 s without. *Applications can choose it since `fe86421`; see the section above.*
- **Send again to members not proven.** Twenty replies at once collide; at 21 members, one round reached most but not all.

## From `fcd8657` to `fc30185`

`fcd8657` is the merge of PR 91 (Phase 2's checklist); `fc30185` is the merge of PR 124 (holding, Phase 3 item 10). Ithrane pins `fcd8657`.

### What breaks the build

- **`Network` has three more methods:** `send_with`, `define_group` and `forget_group`, with no defaults. Every implementation outside Kouneli adds them. In Ithrane those are `kz-sim`'s `SimNetwork`, `kz-net`'s test `Fake` and `kz-node`'s fault double `AnyNet`. Building Ithrane against `fc30185` breaks there and nowhere else.
- **`GroupReceipt` was rebuilt.** `GroupReceipt::accepted(n)` is gone. A receipt is now `GroupReceipt::new(results)`, one `(Destination, Result<SendReceipt, SendError>)` for each member tried, read with `members()`, `delivery()` and the async `delivered()`.
- **`kouneli_core::Backend`,** for anyone implementing a backend outside Kouneli, gains `is_local` with no default, and `send_held` and `close` with defaults.

### A new dependency

- **`kouneli-runner` always depends on `nix` 0.30, with only its `fs` feature,** for the lock that guards creating the keys file (D10). It used to come only with the `serial` feature. An application that approves its dependencies approves this one; Ithrane's lockfile has no `nix` yet.

### What's new in §12

- **Groups (ADR 0011, D76):**
  - `define_group(&[Destination]) -> Result<GroupId, GroupError>`, `forget_group(&GroupId)`, and `group_id(&[Destination])`;
  - `send_group` now sends one copy to each member, where it used to return `Unsupported`;
  - `GroupError` (`Empty`, `TooManyMembers`, `TooManyGroups`, `Closed`), `GroupDelivery` (counts of delivered, unconfirmed, pending and not sent), and the limits `GROUP_MEMBERS_MAX` (64) and `GROUPS_MAX` (16).
- **Held sends (ADR 0012, D77):** `send_with(to, class, payload, &SendOptions)`, with `SendOptions::new().hold(duration)`, cut to `HOLD_MAX` (7 days), and `held_for()`. A hold of zero is `send`.
- **`SendError` gains `UnknownGroup` and `HoldFull`.** It is `#[non_exhaustive]`, so matches already have a catch-all.
- **New invariants:** PRIO-2 (the classes' shares), GROUP-1, STORE-1 and STORE-2.

### What behaves differently

- **Groups:**
  - A group's id depends only on its distinct members, not their order or repeats, so every node that defines the same members gets the same id, and a changed list is a new group. Defining a group already held returns its id.
  - `forget_group` removes the group for every caller on the node. Receipts already returned stay valid.
  - A group send tries every member except the node's own destinations, starting one place later each time. A member that fails doesn't stop the others; its error is in the receipt. The whole send fails only when the node is closed, the group isn't defined on this node, or the payload is above the smallest `max_payload` among the members.
  - `delivered()` on a receipt with no members returns at once.
- **A held send:**
  - It never returns `NoPath`. It is tried at once if a path is known. While it waits, the node asks for the recipient's path at most every 5 minutes. The recipient's next newer announce releases up to 4 of its messages, oldest first, each once its spacing allows. Spacing starts at one proof wait and doubles to an hour, and there are 16 attempts at most.
  - An attempt goes over the recipient's open link if there is one, and the link's acknowledgement settles it. Otherwise it is a single packet, which only the recipient's delivery proof settles. A recipient that doesn't prove deliveries, or proves nothing because no stream takes the message, never settles those attempts: it gets up to 16 copies, and the receipt ends `Unconfirmed`. Proofs are made by the receiving node. Ithrane turns them off (`prove_deliveries(false)` in `kz-net`'s `live.rs`, from its notes on the re-pin to `f01c4ac` under D-30), so it has to turn them on at the nodes that receive held sends.
  - A held message may arrive more than once, and isn't kept across restarts.
  - Limits: 32 held for each destination and 512 in all; past either, the send returns `HoldFull`.
  - If the recipient is heard over a longer route while its old path lives, held sends follow the newer route. Ordinary sends still follow the old path until it expires, up to 7 days by default, as before (Phase 3 item 14 is open).
- **`close()`** ends held messages, whose receipts become `Unconfirmed`. Held sends after it return `Closed`.
- **Priority classes share sending by weight** (D70). `control` is always first; the others share each interface's bytes 8 : 4 : 2 : 1, `consensus` to `bulk`, so `sync` and `bulk` keep moving under sustained `consensus` load. Packets forwarded for others go in `bulk`.
- **A single packet's proof wait** (10 s by default) counts from when its frame leaves the queue. A frame still queued after 60 s is unconfirmed (D61).
- **Paths prefer interfaces that allow encryption** (D74). One that refuses encryption never takes a live path from one that allows it.
- **A link's proof or acknowledgement counts only on that link's own interface** (D63's resolution). One arriving on another interface is dropped.

### Runner, interfaces and vectors

- **`kouneli-runner`:**
  - `Node::set_transport(bool)` switches relaying while the node runs (D73);
  - `NodeThread` runs a node on a thread of its own, for the bindings;
  - `keys::load_or_create` creates the keys file under a lock, and creates and removes `keys.lock` in the keys directory as it does;
  - `NodeOptions`, `EmissionStore` and `NetworkHandle` are otherwise unchanged.
- **`kouneli-iface`:** Bluetooth links and a chunker were added (`InterfaceKind` is `#[non_exhaustive]`). `TcpConfig` and `open_udp` are unchanged.
- **`kouneli-wire`:** unchanged for `NameHash` and `destination_hash`. `ENCRYPTED_MDU` is still 383, so Ithrane's compile-time check holds.
- **Vectors:**
  - new files `groups.toml` and `hold.toml`;
  - new steps `define_group` (`node`, `group`, `aspect`, `members`, `expect`), `forget_group` (`node`, `group`) and `send_group` (`from`, `group`, `class`, `payload`, `tried`, `expect`);
  - `send` takes optional `hold_ms` and `times`;
  - new error kinds `unknown_group` and `hold_full`, and the group kinds `empty`, `too_many_members`, `too_many_groups` and `closed`;
  - in a `send_group`, `"max"` is the smallest `max_payload` among the members other than the sender, or 0 if there are none;
  - a group name keeps the id its first successful `define_group` returned, and a later `define_group` with that name must return the same id.

  A runner that rejects keys and steps it doesn't know needs all of these before it can read the new files. Ithrane's does (`kz-sim/tests/kouneli_vectors/run.rs`).
- **Ithrane's simulator** still answers `send_group` with `Unsupported`, as Kouneli did at `fcd8657`, and its scenarios assert that. It needs groups and holds of its own before it can pass `groups.toml` and `hold.toml`.
