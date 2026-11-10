# Proposal: first API conformance vectors (Phase 0 item 13)

This folder is a draft of `spec/vectors/`, for the human to approve. Spec §12
puts the vectors there, and `spec/` is a protected path, so an agent proposes
them here and the human moves them.

The files are laid out exactly as they would be under `spec/vectors/`, except
this `PROPOSAL.md`:

- `README.md`: the vector format.
- `api/payload-limit.toml`: payloads at `max_payload` arrive whole, one byte
  over is rejected and nothing arrives, at any priority (invariant API-1).
- `api/inbound-bounded.toml`: a full inbound stream drops its oldest
  lowest-priority message and counts the drop (§11, §12, invariant RES-1).
- `api/subscribe-and-peers.toml`: a subscription receives only its aspect, and
  an unknown peer has no link quality (§5, §12).

The vectors test only what §12 states. Where the spec is silent, they avoid
the case and list it below rather than choosing an answer.

## Questions for the spec

1. **`SendError` variants.** §12 names `SendError` but not its variants. The
   vectors refer to the error by kind, `payload_too_large`. Should §12 list the
   variants?
2. **When the incoming message is the lowest priority.** "When full, the oldest
   lowest-priority messages are dropped" doesn't say whether a new message that
   is itself the lowest priority is dropped, or the oldest queued one of that
   class. The vectors avoid this case.
3. **Inbound order.** §12 doesn't say whether an inbound stream yields messages
   in arrival order or priority order. The vectors compare what is in the
   stream as a set.
4. **Inbound capacity.** How capacity is set isn't specified. The vectors take
   it as a per-case parameter, `inbound_capacity`.
5. **Priority order.** The vectors read the §11 list (`control`, `consensus`,
   `payment`, `sync`, `bulk`) as highest first. Should §11 say so?

## Applying it

After approval, and any edits from the answers above:

1. Move `README.md` and `api/` into `spec/vectors/`, and delete this folder.
2. Name the cases in `spec/invariants.toml` for API-1 and RES-1 once a runner
   exists.

A runner comes in Phase 1, in `ami-core`'s tests against the simulator backend,
and later against real backends (invariant API-2). It will need a TOML reader as
a dev-dependency, which needs human approval.
