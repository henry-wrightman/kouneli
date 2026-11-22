# Changes for applications

What changed in the public API (spec §12), in the vectors (`spec/vectors/`), and in the other Ami items an application such as Kizuna links in (`ami-runner`, `ami-iface`, `ami-wire`, `ami-types::limits`), between the commits an application pins. Newest first. An application pins Ami by commit; each section names the commit to move to.

## Since `fc30185`

Not yet a commit to pin: these are on `main` after `fc30185`.

- **`ami-runner`:** `KeysError` and `EmissionError` implement `Display` and `std::error::Error`, so `?` converts them into `Box<dyn Error>`.
- **`ami-node`:** so does `NodeError`, which `ami-runner`'s `Node::start` and `Node::start_with` return.
- **`NodeThread::start`:** when the node can't be made, the `io::Error` wraps the `NodeError` itself instead of its `Debug` text, so its message is the `NodeError`'s.
- **Kotlin:** `AmiError.DataDirectory`'s `reason` is now the error's message, such as "someone else can write to the data directory", instead of a `Debug` form such as "keys: DirectoryExposed". Code that matched on the old text needs changing.

## From `fcd8657` to `fc30185`

`fcd8657` is the merge of PR 91 (Phase 2's checklist); `fc30185` is the merge of PR 124 (holding, Phase 3 item 10). Kizuna pins `fcd8657`.

### What breaks the build

- **`Network` has three more methods:** `send_with`, `define_group` and `forget_group`, with no defaults. Every implementation outside Ami adds them. In Kizuna those are `kz-sim`'s `SimNetwork`, `kz-net`'s test `Fake` and `kz-node`'s fault double `AnyNet`. Building Kizuna against `fc30185` breaks there and nowhere else.
- **`GroupReceipt` was rebuilt.** `GroupReceipt::accepted(n)` is gone. A receipt is now `GroupReceipt::new(results)`, one `(Destination, Result<SendReceipt, SendError>)` for each member tried, read with `members()`, `delivery()` and the async `delivered()`.
- **`ami_core::Backend`,** for anyone implementing a backend outside Ami, gains `is_local` with no default, and `send_held` and `close` with defaults.

### A new dependency

- **`ami-runner` always depends on `nix` 0.30, with only its `fs` feature,** for the lock that guards creating the keys file (D10). It used to come only with the `serial` feature. An application that approves its dependencies approves this one; Kizuna's lockfile has no `nix` yet.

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
  - An attempt goes over the recipient's open link if there is one, and the link's acknowledgement settles it. Otherwise it is a single packet, which only the recipient's delivery proof settles. A recipient that doesn't prove deliveries, or proves nothing because no stream takes the message, never settles those attempts: it gets up to 16 copies, and the receipt ends `Unconfirmed`. Proofs are made by the receiving node. Kizuna turns them off (`prove_deliveries(false)` in `kz-net`'s `live.rs`, from its notes on the re-pin to `f01c4ac` under D-30), so it has to turn them on at the nodes that receive held sends.
  - A held message may arrive more than once, and isn't kept across restarts.
  - Limits: 32 held for each destination and 512 in all; past either, the send returns `HoldFull`.
  - If the recipient is heard over a longer route while its old path lives, held sends follow the newer route. Ordinary sends still follow the old path until it expires, up to 7 days by default, as before (Phase 3 item 14 is open).
- **`close()`** ends held messages, whose receipts become `Unconfirmed`. Held sends after it return `Closed`.
- **Priority classes share sending by weight** (D70). `control` is always first; the others share each interface's bytes 8 : 4 : 2 : 1, `consensus` to `bulk`, so `sync` and `bulk` keep moving under sustained `consensus` load. Packets forwarded for others go in `bulk`.
- **A single packet's proof wait** (10 s by default) counts from when its frame leaves the queue. A frame still queued after 60 s is unconfirmed (D61).
- **Paths prefer interfaces that allow encryption** (D74). One that refuses encryption never takes a live path from one that allows it.
- **A link's proof or acknowledgement counts only on that link's own interface** (D63's resolution). One arriving on another interface is dropped.

### Runner, interfaces and vectors

- **`ami-runner`:**
  - `Node::set_transport(bool)` switches relaying while the node runs (D73);
  - `NodeThread` runs a node on a thread of its own, for the bindings;
  - `keys::load_or_create` creates the keys file under a lock, and creates and removes `keys.lock` in the keys directory as it does;
  - `NodeOptions`, `EmissionStore` and `NetworkHandle` are otherwise unchanged.
- **`ami-iface`:** Bluetooth links and a chunker were added (`InterfaceKind` is `#[non_exhaustive]`). `TcpConfig` and `open_udp` are unchanged.
- **`ami-wire`:** unchanged for `NameHash` and `destination_hash`. `ENCRYPTED_MDU` is still 383, so Kizuna's compile-time check holds.
- **Vectors:**
  - new files `groups.toml` and `hold.toml`;
  - new steps `define_group` (`node`, `group`, `aspect`, `members`, `expect`), `forget_group` (`node`, `group`) and `send_group` (`from`, `group`, `class`, `payload`, `tried`, `expect`);
  - `send` takes optional `hold_ms` and `times`;
  - new error kinds `unknown_group` and `hold_full`, and the group kinds `empty`, `too_many_members`, `too_many_groups` and `closed`;
  - in a `send_group`, `"max"` is the smallest `max_payload` among the members other than the sender, or 0 if there are none;
  - a group name keeps the id its first successful `define_group` returned, and a later `define_group` with that name must return the same id.

  A runner that rejects keys and steps it doesn't know needs all of these before it can read the new files. Kizuna's does (`kz-sim/tests/ami_vectors/run.rs`).
- **Kizuna's simulator** still answers `send_group` with `Unsupported`, as Ami did at `fcd8657`, and its scenarios assert that. It needs groups and holds of its own before it can pass `groups.toml` and `hold.toml`.
