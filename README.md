# Kouneli

[![CI on main](https://github.com/henry-wrightman/kouneli/actions/workflows/pr.yml/badge.svg?branch=main)](https://github.com/henry-wrightman/kouneli/actions/workflows/pr.yml?query=branch%3Amain)

Kouneli (κουνέλι, "rabbit") is a network layer that doesn't care what it runs over. Nodes are named by cryptographic keys, not IP addresses, so the same identity, addressing, encryption and delivery rules hold over the internet, local Wi-Fi, Bluetooth, LoRa radio or a later link. An application sends to a key and gets a receipt; which link carried the message is Kouneli's business.

It is written in Rust, with a wire format that began as [Reticulum](https://reticulum.network)'s, and is built first for [Ithrane](#built-for-ithrane), a ledger that keeps working when the internet doesn't.

**Alpha.** It runs over TCP and UDP today. Nothing is sent over LoRa yet: see [Status](#status). The API may change between versions, and nobody outside the project has audited its security, so don't rely on it to protect anything that matters yet.

**Kouneli is its own network, not a Reticulum client.** Its packet format still matches Reticulum 1.6.0's, and announces, links and single messages are tested against it, but it doesn't follow later releases: 1.6.2, by its release notes, drops traffic without a proof of work, which Kouneli doesn't make ([ADR 0019](docs/adr/0019-own-network.md)). To reach Reticulum's network or its apps, use Reticulum.

## How it works

```
     applications: Ithrane, messaging, tools
                      │
        public API: the Network trait (spec §12)
                      │
     the node: identity, routing, encrypted links,
     delivery, priority classes, limits
                      │
   TCP · UDP · Bluetooth LE · LoRa · packet radio · WebSocket
```

1. **Identity.** A node makes its own key pairs and keeps them. An address is a 16-byte hash of its identity and an application's name, such as `ithrane.zone`. It says nothing about location, so it stays the same when a node moves from one link to another.
2. **Finding each other.** Nodes announce their addresses in signed messages. Nodes set to relay pass them on, and each node learns a path from the announces it hears. There is no central server or directory.
3. **Sending.** Messages are encrypted to the recipient, and relays can't read them. The first send also opens an encrypted link with forward secrecy, which later sends use. A message of up to 382 bytes fits one packet; larger data goes as a transfer of up to 8 MiB.
4. **Receipts.** The recipient's node answers with a signed proof or the link's acknowledgement, so the sender learns that a message reached the recipient's node, or that no answer is coming.
5. **Recipients that are away.** A sender can ask its node to hold a message for up to 7 days and send it when the recipient appears.
6. **Scarce links.** Every message has a priority class, and higher classes get more of a busy link without starving the rest. Every queue, table and retry has a limit, and radio interfaces enforce their region's airtime rules.

Optional features, such as reaching a whole group with one LoRa transmission, travel in ordinary packets between nodes that both offer them. They are off by default.

## Built for Ithrane

[Ithrane](https://ithrane.dev) is a ledger whose local zones keep finalizing payments when they are cut off, and reconcile when links return. That needs a network that survives losing the internet, and it shaped much of what Kouneli offers:

| Ithrane needs | Kouneli offers |
| --- | --- |
| Votes to get through while nodes catch up | The `consensus`, `payment` and `sync` classes, in that order |
| To reach a zone's validators at once | Group delivery, with a receipt for each member |
| To reach someone who was out of range | Held messages, sent when they reappear |
| Validators to find each other without a directory | Application data in signed announces |
| Public nodes that strangers can't crowd out | Listeners with limits per address and network, and room kept for known peers |

The dependency goes one way. Kouneli knows nothing about ledgers, payments or consensus, and anything else can use it the same way. Ithrane uses only the public API, which the two projects share, with its test vectors, as a contract. It pins Kouneli by commit and runs a node inside its own process. It doesn't use group delivery yet: it still sends to each validator in turn.

## Status

| Part | State |
| --- | --- |
| TCP and UDP | Working, and tested against the reference Reticulum 1.6.0 |
| Relaying, links, transfers, held messages, group delivery | Working |
| Android library (Kotlin) | Built; the interop suite passes on an emulator |
| Bluetooth LE between phones | Built, not yet run on real phones |
| LoRa (RNode) and packet radio (KISS) | Drivers built, but nothing is transmitted until real hardware and the regulations have been checked |
| Browsers | The gateway, the node that runs in a page and its JavaScript bindings are built, and tested in Chrome and Node; no npm package yet |
| iOS | Planned |

Nodes run on Linux; macOS is for development. Windows isn't supported.

`docs/phase-2-checklist.md` and `docs/phase-3-checklist.md` list what is left.

## Try it

Two nodes in one process find each other over TCP, and one sends the other messages and waits for proof of delivery:

```sh
cargo run -p kouneli-runner --example two_nodes
```

## Where to go next

- **Building an application:** [`docs/using-kouneli.md`](docs/using-kouneli.md), then the [example's source](crates/kouneli-runner/examples/two_nodes.rs). Read [`docs/api-changelog.md`](docs/api-changelog.md) before moving to a newer commit.
- **Running a node:** [`docs/running-kounelid.md`](docs/running-kounelid.md).
- **How and why it is designed this way:** [`spec/kouneli-spec.md`](spec/kouneli-spec.md) is the specification and is authoritative; [`docs/adr/`](docs/adr) records the decisions.
- **Contributing, people and agents alike:** [`CONTRIBUTING.md`](CONTRIBUTING.md).
- **Reporting a vulnerability:** [`SECURITY.md`](SECURITY.md).

## Layout

```
spec/        specification, invariants, API conformance vectors (protected)
docs/        guides, decision records (adr/), the decision register, phase checklists
crates/      the Rust workspace: the protocol crates, the node runner, the kounelid daemon, bindings, simulator
android/     the Android library, the interop rig's app and the Kotlin vector runner
interop/     the rig that tests Kouneli against the reference Reticulum 1.6.0
xtask/       harness checks and project tooling
tools/       scripts the harness uses, such as the testing lock
```

## License

Except for the Gradle wrapper in `android/`, which is Apache-2.0 only, Kouneli is licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Kouneli, as defined in the Apache-2.0 license, is dual licensed as above, without any additional terms or conditions.

Kouneli's wire format comes from Reticulum's protocol, in an independent implementation. It isn't affiliated with the Reticulum project. [`docs/provenance.md`](docs/provenance.md) says where its knowledge of the protocol comes from.
