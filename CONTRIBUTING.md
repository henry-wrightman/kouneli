# Contributing to Kouneli

People and coding agents follow the same rules here, whichever tools they use.

## Before you start

- **Read [`AGENTS.md`](AGENTS.md).** It has the rules, the workflow and who can merge what. If you use an agent, make sure it reads that file.
- **Open an issue first** for a change to the protocol, the public API or the dependencies. These need a decision before code.
- **Don't edit the protected paths** in [`xtask/protected-paths.txt`](xtask/protected-paths.txt), such as `spec/`, CI and the harness. Propose the change in an issue instead.
- **Don't copy from the reference Reticulum implementation,** neither code nor documentation. [`docs/provenance.md`](docs/provenance.md) explains why.

## Making a change

1. Install Rust with `rustup`, [`just`](https://just.systems), and Python 3.9 or later. `rust-toolchain.toml` picks the Rust version.
2. Branch from an up-to-date `main`, one concern at a time. The checks compare your branch with `origin/main`, so don't commit to your fork's `main`. Write the failing test first.
3. Run `just quick` while you work, and `just done` before you call it finished. [`docs/testing.md`](docs/testing.md) lists the heavier tiers and what each needs.
4. Open a pull request and fill in its template. Say what you haven't verified.

A maintainer reviews every pull request from outside. You answer for what you submit, whether or not an agent wrote it.

## Agents

- **Claude Code** gets hooks from `.claude/`: they block edits to protected paths and some risky commands, format Rust after an edit, and run `just done` before it stops. They are small Python scripts that run on your computer, so read them first.
- **Other agents** have no hooks here. They rely on `AGENTS.md`, `just done` and CI.

## Licence

Contributions are licensed as the [README](README.md#license) says: MIT or Apache-2.0, at the user's option.

Report vulnerabilities privately, as [`SECURITY.md`](SECURITY.md) describes, not in an issue.
