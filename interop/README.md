# Interop rig

This rig runs Kouneli against the pinned reference Reticulum, `rns` 1.6.0 (ADR 0004, decision register D16 and D49). The pin doesn't move: the rig checks Kouneli's code against an implementation we didn't write, and isn't a promise to work with Reticulum (ADR 0019). The reference runs only as a separate program, never as a Cargo dependency, and only on 127.0.0.1.

## Install the reference

```sh
interop/setup.sh [python]
```

This creates `target/interop/venv` with the given Python (default `python3.12`; the pinned wheels are for 3.12 on macOS arm64 and Linux x86_64). It installs `requirements.txt` with `--require-hashes --only-binary :all: --no-deps`, and prints the venv's Python.

## Run the interop tests

```sh
KOUNELI_INTEROP_PYTHON=$(interop/setup.sh) cargo test -p kounelid --test 'interop*' -- --ignored
```

Each test starts `kounelid` listening on 127.0.0.1 and the reference as its TCP client, then checks what crossed. `interop_frames` also captures the frames and checks the sizes ADR 0004 records. `interop_udp` gives each side a UDP socket on 127.0.0.1 instead. The tests are `#[ignore]`d, so `just check` skips them. Run with `--ignored` but without `KOUNELI_INTEROP_PYTHON`, they fail.

## Files

- **`reference_peer.py`:** Kouneli's own driver for the reference, written against its public API.
  - It writes the reference's config: one TCP client, TCP server or UDP interface on 127.0.0.1, no shared instance, and no LAN discovery. Flags turn on transport, stamping and stamp enforcement, all off by default. With stamping on, its announces carry stamps of value 8 rather than the reference's 25, which takes about a minute of proof of work on average.
  - It prints events as JSON lines and takes commands on stdin. The list is in the file.
- **`frame_proxy.py`:** a TCP proxy that sits between two peers and writes every frame it sees, in hex, to a JSON lines file. Use it to capture what the reference sends, for example to confirm a fact ADR 0004 marks *observe*:

  ```sh
  python3 interop/frame_proxy.py 47312 47311 capture.jsonl
  ```

  Here `kounelid` listens on 47311, and the reference connects to 47312.
- **`known_answers.py`:** writes the known-answer fixtures Kouneli's tests read, from the reference's library on fixed inputs (ADR 0004, "Known answers"). Run it again when a fixed input is added:

  ```sh
  target/interop/venv/bin/python -I interop/known_answers.py crates/kouneli-crypto/tests/fixtures/reference.txt crates/kouneli-wire/tests/fixtures/reference.txt
  ```

  A token, a sealed packet and the announces carry randomness or the time, so those lines change on every run, and so does the emission time `kouneli-wire`'s test expects.
- **`rnode_capture.py`:** captures what the reference writes to an RNode, with a pseudo-terminal standing in for the device (ADR 0005, D54).
  - It opens the pty itself and takes no port, so it can't reach a real radio.
  - It logs both directions in hex to a JSON lines file, and answers only by the rules it is given.
  - `rnode_replies.json` holds the answers ADR 0005 observed. With them, the reference configures the "device" and then announces:

  ```sh
  target/interop/venv/bin/python -I interop/rnode_capture.py CONFIG_DIR capture.jsonl interop/rnode_replies.json 20 5
  ```

  Arguments after the replies file are the seconds to run, how many announces to send, and optionally the size of a plain packet to send with each one. The reference's own log goes to `CONFIG_DIR/logfile`.
- **`rnode_capture.py --kiss`:** the same capture with a KISS TNC in place of the RNode (ADR 0015, D101): a `KISSInterface` at 9,600 baud, with TNC settings that differ from the reference's defaults, so each byte shows its setting was applied.
  - `--flow-control` turns on the reference's flow control.
  - `--callsign=CALL` and `--id-interval=SECONDS` make it identify.
  - To play a TNC that answers each data frame with READY:

  ```sh
  echo '[{"after": "c000", "send": "c00f01c0"}]' > ready.json
  target/interop/venv/bin/python -I interop/rnode_capture.py --kiss --flow-control CONFIG_DIR capture.jsonl ready.json 12 3 400
  ```
- **`ifac_capture.py`:** runs two reference peers through `frame_proxy.py` with the interface access code settings varied: none, a network name, a passphrase, sizes from 8 to 512 bits, and mismatches. It records the frames, what each side received and the reference's log lines (ADR 0017 decision 5; ADR 0004, "Interface access codes"). `captures/ifac.jsonl` keeps one run:

  ```sh
  target/interop/venv/bin/python -I interop/ifac_capture.py "$PWD/target/interop/venv/bin/python" OUT_DIR
  ```

  `reference_peer.py` takes the settings as `--network-name`, `--passphrase` and `--ifac-size`.

## Rules

- **No code from the reference.** Nothing here is copied or adapted from its code or documentation text (spec §4, §17). `captures/` does hold log lines the running reference wrote.
- **Network:** the reference reaches only 127.0.0.1, and never a radio.
- **No upgrades:** the pin stays at 1.6.0 (ADR 0019).
