//! Ami mode (spec §11, ADR 0013): messages between Ami nodes carried in
//! ordinary packets, and the capabilities a node offers in its announces.
//! Its first capability is group delivery's stage 2 (ADR 0016, D87): the
//! keys each sender gives the members of a group, and their acceptance.
//!
//! State machines with no I/O and no engine, as in `ami-delivery`:
//! `ami-node` wires them in. Everything is bounded (spec §2). Empty until
//! stage 2's part 1 fills it.
