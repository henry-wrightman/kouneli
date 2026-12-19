# Where Kouneli's protocol knowledge comes from

Kouneli's wire format began as [Reticulum](https://reticulum.network)'s, in Kouneli's own implementation. Kouneli is its own network and doesn't follow Reticulum's releases after 1.6.0 ([ADR 0019](adr/0019-own-network.md)). It isn't affiliated with or endorsed by the Reticulum project. The reference implementation's README says the protocol itself was dedicated to the public domain in 2016. The reference implementation has its own licence, which adds conditions to an MIT-style grant, so Kouneli's rules forbid copying its code or documentation text, and ask for knowledge to come from observed behaviour and public descriptions (spec §4).

Much of Kouneli was written by AI agents under human direction.

## Public descriptions and observed behaviour

Most of the protocol comes from the manual, the release notes, and captures of the pinned reference, `rns` 1.6.0, running as a separate program. [ADR 0004](adr/0004-reference-pin.md) records the facts and how each is known. `interop/captures/` holds some of those captures, log lines included. What Kouneli knows of the RNode's serial protocol was observed: neither its firmware nor the reference's driver was read ([ADR 0005](adr/0005-rnode-host-protocol.md)).

## Where the reference's source was read

The decision records name these. Each led to a description in prose, in the record linked.

| What was read about | Recorded in | What Kouneli built with it |
| --- | --- | --- |
| **Interface access codes:** how the keys, the signature and the mask are made, including a fixed 32-byte salt | [ADR 0004](adr/0004-reference-pin.md) | `AccessCode` in `kouneli-wire` (D131). ADR 0004 says one session read the source and wrote only the description, and the code was built from it by a session that never saw the source |
| **KISS interfaces:** the order of settings, flow control and identification | [ADR 0015](adr/0015-kiss.md) | The KISS session and driver in `kouneli-iface` (D102). The KISS interface's frames were then captured (D101), and the ADR marks what was read and not observed. Nothing records whether the code's author had seen the source. KISS framing itself is a public format older than Reticulum |
| **Group destinations:** their keys, addresses and why relays don't forward them | [ADR 0011](adr/0011-group-delivery.md), [ADR 0016](adr/0016-group-stage-2.md) | Nothing compatible: Kouneli's group delivery is its own design |
| **Application data in announces:** how a stamp is found and removed | [ADR 0013](adr/0013-kouneli-mode.md) | Where Kouneli mode puts its own field, so the reference doesn't mistake it for a stamp |
| **Stamps:** how the last two bytes give the link cost | [ADR 0004](adr/0004-reference-pin.md) | Nothing: Kouneli makes no stamps |

Reticulum-rs, a third-party port, also had its source read, to judge whether to depend on it ([ADR 0002](adr/0002-reticulum-rs-completeness.md)). Kouneli doesn't use it.

Since ADR 0019 (2026-12-19) the reference's source isn't read again. This list is drawn from the project's records. A reading that nobody recorded wouldn't be on it.

## What hasn't been done

No lawyer has reviewed this, and nobody has compared Kouneli's code with the reference's. If you find text or code here that looks copied, please open an issue.
