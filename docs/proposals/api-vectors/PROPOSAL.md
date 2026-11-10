# Proposal: first API conformance vectors (Phase 0 item 13)

This folder is a draft of `spec/vectors/`, for the human to approve. Spec §12
puts the vectors there, and `spec/` is a protected path, so an agent proposes
them here and the human moves them.

The files are laid out exactly as they would be under `spec/vectors/`, except
this `PROPOSAL.md` and `spec.patch`:

- `README.md`: the vector format.
- `api/payload-limit.toml`: payloads at `max_payload` arrive whole, one byte
  over is rejected and nothing arrives, at any priority (invariant API-1).
- `api/inbound-bounded.toml`: inbound streams are bounded, drop the lowest
  class first and the oldest within it, never let a lower class displace a
  higher one, and yield higher classes first (§11, §12, RES-1, PRIO-1).
- `api/subscribe-and-peers.toml`: a subscription receives only its aspect, and
  an unknown peer has no link quality (§5, §12).

## Spec changes the vectors depend on

The first draft found five places where §11 and §12 were silent.
`spec.patch` answers them as follows, and the vectors assume those answers.

1. **`SendError` variants.** A closed, `#[non_exhaustive]` set of reasons an
   application can act on: `PayloadTooLarge { max }`, `NoPath`,
   `QueueFull { class }`, `RateLimited`, `NotPermitted` and `Closed`. The
   vectors name them in snake case. This changes the §12 API, which is a
   protected change in both Ami and Kizuna.
2. **Which message a full stream drops.** It chooses from the queued messages
   plus the arriving one: the lowest class present, and within it the oldest.
   An arriving message of a strictly lower class than everything queued drops
   itself; a lower class never displaces a higher one (PRIO-1).
3. **Inbound order.** Higher classes first, then arrival order at this node.
   Nothing else is guaranteed: not across classes, senders, or send order.
   Kizuna orders ledger events itself.
4. **Inbound capacity.** Set by node configuration, not by `subscribe`: a
   default per stream, overrides per aspect, and a total in bytes. The §12
   signatures don't change. The vectors' `inbound_capacity` is that setting.
5. **Priority order.** §11's list runs from highest to lowest:
   `control`, `consensus`, `payment`, `sync`, `bulk`.

## Applying it

After approval, on a branch from `main`:

1. `git apply docs/proposals/api-vectors/spec.patch`
2. Move `README.md` and `api/` into `spec/vectors/`.
3. Delete this folder, including `spec.patch`.

Once a runner exists, name its tests for API-1, RES-1 and PRIO-1 in
`spec/invariants.toml`.

A runner comes in Phase 1, in `ami-core`'s tests against the simulator backend,
and later against real backends (invariant API-2). It will need a TOML reader as
a dev-dependency, which needs human approval.
