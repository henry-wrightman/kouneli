# ADR 0019: Kouneli is its own network, and stops following Reticulum

Status: accepted (2026-12-19, the human; D144). It supersedes ADR 0001's aim of working with Reticulum networks, and ends ADR 0004's plan to move the reference pin. It takes effect in the spec with the human's §1, §4, §6 and §7 patch. No code changes.

## Context

**What we have.** Kouneli speaks the wire protocol of the reference Reticulum, `rns` 1.6.0, through its own implementation (ADR 0002), and is tested against that release (ADR 0004). Spec §1 asks for that compatibility "while it is useful, as an optional mode".

**What changed.** `rns` 1.6.2 came out on 2026-12-02. Its release notes say it drops announces, path requests and link requests that carry no stamp, a proof of work, and the manual documents no way to turn that off. Kouneli makes no stamps, so current Reticulum nodes should ignore it. We haven't run 1.6.2 to confirm this; with enforcement turned on, 1.6.0 does ignore Kouneli's announces (ADR 0004).

**What following it would take.**
- **Stamps,** at a default difficulty that took about a minute on one core for each announce (ADR 0004), and a §13 change, since v0 leaves proof of work out.
- **More reading of the reference's source.** We found no public text that says how a stamp is computed. Spec §4 asks for observed behaviour and public descriptions only, and the licence review of what was already read is still open (`docs/provenance.md`).
- **Following further changes.** The release notes and manual say the old stamp format will be removed later.

**What it would give.** Reticulum's public network and applications, such as Sideband. Public counts read on 2026-12-19, which miss private nodes:
- rmap.world listed 838 nodes. Of the 646 transport instances it listed, 283 ran 1.6.2, 17 days after its release. It says it accepts connections from the reference implementation only.
- For scale, MeshCore's map had about 28,700 nodes heard in the past week, and one Meshtastic map listed 9,867.

**Who needs it.** Not Ithrane: its nodes all run Kouneli. We know of no other application that uses Kouneli.

## Decisions

1. **Kouneli is its own network.** It doesn't follow Reticulum releases after 1.6.0, makes no stamps, and doesn't promise to work with Reticulum nodes or applications.
2. **The wire format stays as it is for now.** It works and is tested. From here it is Kouneli's to change when something needs it, by a spec change. The first change that breaks compatibility with 1.6.0 must also say how nodes tell the two formats apart, since nothing does today: Kouneli mode's version is inside an announce's data, so a reader must already know the packet format to find it.
3. **The pin stays at `rns` 1.6.0 for good.** The interop tests and known answers stay, as a check of Kouneli's code against an implementation we didn't write. If a later format change makes one of them meaningless, that change says so and says what replaces it.
4. **The reference's source isn't read again.** Nothing left to build needs it.
5. **Access codes needn't match the reference's.** They exist for private links between Kouneli nodes (ADR 0017, decision 5). Before radios and `kounelid` take them, an agent proposes a design of Kouneli's own for the human to decide. Until then the code on TCP and UDP stays as built (D131, D132).
6. **Radios are unaffected.** RNode and KISS are protocols between a computer and its radio. Kouneli's use of them doesn't depend on joining Reticulum's network.

## Consequences

- **Lost:** Reticulum's nodes as relays, and its applications as peers, except nodes on releases before 1.6.2 that don't enforce stamps. Only 1.6.0 is tested.
- **Gained:** room to change what compatibility fixes today, such as the 500-byte packet and the 382-byte message, the anonymous sender of a single packet, and a priority class relays can't see.
- **Dropped from the plans:** producing stamps, and observing two more relay behaviours of the reference (Phase 3 item 19).
- **The licence review still stands.** This stops new readings; it doesn't undo the ones in `docs/provenance.md`.
- **The README and release notes** say Kouneli's format comes from Reticulum's, and that it isn't a Reticulum client.

## Alternatives

- **Support 1.6.2 now.** Right if people are to use Kouneli with Reticulum's applications or relays. Nobody has asked for that.
- **Stay on 1.6.0 and promise to catch up later.** It leaves readers expecting a compatibility nobody is building.
- **Replace the wire format now.** A lot of work with nothing that needs it yet, and it would lose the interop tests.

## Revisit when

An application needs Reticulum's network, or someone publishes a description of stamps under terms Kouneli can use and wants to build on it.
