# API conformance vectors

Vectors for the public API in spec §12. They are shared with Kizuna, and the
same files run against every backend and the simulator (invariant API-2).
They describe behaviour only: no backend types, wire formats or timings.

## Layout

One TOML file per behaviour under `api/`. Each file has:

- `format`: the vector format version, currently 1.
- `spec`: the spec sections the file tests.
- `invariants`: the ids in `spec/invariants.toml` the file covers.
- `description`: one sentence.
- `[[case]]`: one or more cases, each with a `name`, a `description`, the
  `nodes` it needs, an optional `inbound_capacity`, and a list of `[[case.step]]`.

## Nodes and destinations

Every node in a case is reachable from every other node over one simulated
link with no loss. `to = "b"` means node `b`'s destination for the step's
`aspect` (spec §5).

## Payloads

A payload is a table:

- `len`: an integer, or `"max"` / `"max+1"` relative to `max_payload` for the
  step's destination as reported by the sending node.
- `byte`: the value every byte holds (0 to 255). Payloads in one case use
  different bytes so they can be told apart.

## Steps

| `op` | Fields | Meaning |
| --- | --- | --- |
| `subscribe` | `node`, `aspect` | The node subscribes to the aspect. Later steps refer to this stream. |
| `send` | `from`, `to`, `aspect`, `class`, `payload`, `expect` | Calls `send`. `expect` is `"ok"` or `{ error = "<kind>" }`. |
| `settle` | none | Waits until every sent message has been delivered or dropped. |
| `expect_inbound` | `node`, `aspect`, `payloads`, `dropped` | Reads the stream without blocking: the messages present, as a set, must match `payloads`, and the stream's drop count must equal `dropped`. |
| `expect_link_quality` | `node`, `peer`, `present` | Whether `link_quality(peer)` returns a value. |

Priority classes are written as in spec §11: `control`, `consensus`,
`payment`, `sync`, `bulk`, highest first.

Error kinds name the reason, not a type: `payload_too_large`.
