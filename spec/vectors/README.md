# API conformance vectors

Vectors for the public API in spec §12. They are shared with Ithrane, and the
same files run against every backend and the simulator (invariant API-2).
They describe behaviour only: no backend types, wire formats or timings.

## Layout

One TOML file per behaviour under `api/`. Each file has:

- `format`: the vector format version, currently 1.
- `spec`: the spec sections the file tests.
- `invariants`: the ids in `spec/invariants.toml` the file covers.
- `description`: one sentence.
- `[[case]]`: one or more cases, each with a `name`, a `description`, the
  `nodes` it needs, an optional `inbound_capacity` (the per-stream capacity a
  node is configured with, spec §12), and a list of `[[case.step]]`.

## Nodes and destinations

Every node in a case is reachable from every other node with no loss:
directly, as in the simulator and over TCP, or through one relay, as browser
nodes reach each other through a gateway (D142). A node proves delivery only of what it hands to a stream
(spec §10), so a held send to a node that hasn't subscribed stays held. `to = "b"` means node `b`'s destination for the step's
`aspect` (spec §5).

Before the first step that names a node's destination for an aspect, a runner
registers that destination and waits until every other node knows a path to
it. The vectors test the API, not discovery, so a vector can't name a
destination it expects to be unreachable.

## Payloads

A payload is a table:

- `len`: an integer, or `"max"` / `"max+1"` relative to `max_payload` for the
  step's destination as reported by the sending node. In `expect_inbound`, they
  mean the length the matching send used: the same destination, aspect and
  `byte`.
- `byte`: the value every byte holds (0 to 255). Payloads in one case use
  different bytes so they can be told apart.

## Steps

| `op` | Fields | Meaning |
| --- | --- | --- |
| `subscribe` | `node`, `aspect` | The node subscribes to the aspect. Later steps refer to this stream. |
| `send` | `from`, `to`, `aspect`, `class`, `payload`, `hold_ms`, `times`, `expect` | Calls `send`, or `send_with` with a hold of `hold_ms` milliseconds when it is present and not zero. `times`, 1 if absent, makes the same call that many times, each expecting `expect`. `expect` is `"ok"` or `{ error = "<kind>" }`. |
| `settle` | none | Waits until every sent message has been delivered or dropped. |
| `expect_inbound` | `node`, `aspect`, `payloads`, `dropped` | Reads the stream without blocking until it is empty: the messages must match `payloads` in the order the stream yields them (spec §12: higher classes first, then arrival order), and the stream's drop count must equal `dropped`. |
| `expect_link_quality` | `node`, `peer`, `present` | Whether `link_quality(peer)` returns a value. |
| `define_group` | `node`, `group`, `aspect`, `members`, `expect` | Calls `define_group` on `node` with each member node's destination for `aspect`. `group` names the group for later steps. `expect` is `"ok"` or `{ error = "<group kind>" }`. |
| `forget_group` | `node`, `group` | Calls `forget_group` on `node`. |
| `send_group` | `from`, `group`, `class`, `payload`, `tried`, `expect` | Calls `send_group`. `tried` lists the member nodes the receipt names (see Groups); empty when the send fails as a whole. `expect` is `"ok"` or `{ error = "<kind>" }`. |
| `set_announce_data` | `node`, `aspect`, `data`, `expect` | Calls `set_announce_data`. `expect` is `"ok"` or `{ error = "<announce kind>" }`. |
| `announces` | `node`, `aspect`, `expect` | Calls `announces` and keeps the stream for later steps. `expect` as for `set_announce_data`. |
| `expect_announces` | `node`, `aspect`, `heard`, `dropped` | Names each `from` node's destination for `aspect` (registering and announcing it, as for `to`), in order, then reads the node's announce stream without blocking until it is empty: the announces must be exactly `heard`, in that order, each from that node's destination and identity with that `data`, and the stream's drop count must equal `dropped`. |

Priority classes are written as in spec §11: `control`, `consensus`,
`payment`, `sync`, `bulk`, from highest to lowest.

Error kinds are the `SendError` variants in spec §12, in snake case:
`payload_too_large`, `no_path`, `queue_full`, `rate_limited`, `not_permitted`,
`closed`, `unknown_group` and `hold_full`. Group kinds are `GroupError`'s: `empty`,
`too_many_members`, `too_many_groups` and `closed`. Announce kinds are
`AnnounceDataError`'s: `too_large`, `reserved`, `reserved_aspect`,
`too_many_aspects`, `too_many_streams`, `closed` and `unsupported`. They name the reason, so
other languages can use the same files.

## Groups

- Members are node names, each meaning that node's destination for the step's
  `aspect`, registered and announced as for `to`. They are passed in the order
  listed, repeats included.
- A group name holds for the whole case. The first successful `define_group`
  with it binds it to the id returned; a later one on any node must return the
  same id, since spec §12 derives the id from the members alone.
  `send_group` and `forget_group` pass that id to their node, whether or not
  that node defined it.
- In `send_group`, `"max"` and `"max+1"` are relative to the smallest
  `max_payload` the sender reports for the members other than itself, or 0 if
  there are none, and in `expect_inbound` they mean the length that send used.
- `tried` must be exactly the members the receipt lists, compared without
  regard to order, and every one of their results must be a receipt, not an
  error. It says nothing about delivery.

## Announce data

- `data` is a table: `len` and `byte` as for a payload, with `len` an
  integer, or `hex`, the bytes as an even number of hex digits.
- Every node runs with Kouneli mode off, so the data set is the data heard.
- A change to a destination already announced goes out at once, within the
  node's pace (spec §12); a `settle` after it lets it arrive. No case changes
  data more than 4 times after a destination is first announced.

Steps that send several messages put a `settle` between sends wherever the
case depends on arrival order.
