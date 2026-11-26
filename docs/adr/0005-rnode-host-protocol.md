# ADR 0005: The RNode host protocol, from observed behaviour

Status: accepted (2026-11-16) as the basis for Kouneli's RNode driver (Phase 1 item 11). The host side was observed; each fact about the device's side is confirmed or corrected on a real RNode before any radio interface opens.

## Context

Kouneli must drive LoRa radios that run the RNode firmware, over USB serial (spec §7). The driver needs the serial protocol between host and device: how to find the device, set the radio, turn it on, and pass packets.

**Sources.** Spec §4 allows observed behaviour and public descriptions only. As far as we know, the protocol's command bytes are written down only in source code: the RNode firmware's (GPL-3.0) and the reference's `RNodeInterface`. Neither was read. The human chose to observe the pinned reference (`rns` 1.6.0) driving a pseudo-terminal instead of a radio, then confirm the device's side on real hardware without transmitting (decision register D54).

**Method.** `interop/rnode_capture.py` opens a pty, gives its name to the reference as an `RNodeInterface` port using the manual's documented config options, and plays the device. It logs every byte the host writes and answers only by rules it is given. Nothing transmits.

- **Settings used:** 869.525 MHz, 125 kHz, SF 8, CR 5, TX power 0. That's a channel in spec §7's EU 10% band, though no radio was involved.
- **Reproducing it:** the configured run can be rerun with `interop/rnode_replies.json` (see `interop/README.md`). The other runs need their own rules files:
  - **The detect sweep:** one file per candidate, `[{"after": "c00873c0", "send": "c008XXc0"}]`.
  - **The run without echoes:** the detect rule alone.
  - **The received announce:** the replies plus one rule that sends back a data frame from an earlier capture.

*Observed* means a capture showed it. *Inferred* means it was worked out from what the captures showed. *Hardware* means a real RNode must confirm it.

## Facts recorded

### Framing

- Every message in both directions is a KISS-style frame: `0xC0` (FEND), a command byte, then data, then `0xC0`. *Observed*
- In data, `0xC0` is sent as `DB DC` and `0xDB` as `DB DD`. No raw `0xC0` appears inside a frame. *Observed* for the host's data frames, over 15 announces.
- The host unescapes the device's frames the same way. *Observed:* the host accepted a replayed announce that carried `DB DC` and `DB DD`.
- The device escapes its own frames the same way. *Hardware*

### Finding the device

- After opening the port, the host waits about 2 s. It then writes `C0 08 73 C0 50 00 C0 48 00 C0 49 00 C0`: command `0x08` with `0x73`, then commands `0x50`, `0x48` and `0x49`, each with `0x00`. *Observed*
- **The host accepts only `C0 08 46 C0` as the detect answer.** *Observed:* of the 256 single-byte replies to command `0x08`, only `0x46` passed detection; the others, including `0x47`, led to "Could not detect device". That a real device sends this: *Hardware*
- **Commands `0x50`, `0x48` and `0x49` need no answer to pass detection.** *Observed.* What they ask, and what a real device answers: *Hardware*
- Without a detect reply, the host gives up at once and retries every 5 to 8 seconds. *Observed*

### Setting the radio

About 0.2 s after the detect reply, the host writes one frame per setting, each value big-endian. The bytes are *Observed*. Their meanings are *Inferred* from the values matching the config.

| Command | Data | Setting |
| --- | --- | --- |
| `0x01` | 4 bytes | Frequency in Hz (`33 D3 E6 08` = 869,525,000) |
| `0x02` | 4 bytes | Bandwidth in Hz (`00 01 E8 48` = 125,000) |
| `0x03` | 1 byte | TX power in dBm (`00`) |
| `0x04` | 1 byte | Spreading factor (`08`) |
| `0x05` | 1 byte | Coding rate as the `x` in 4/x (`05`) |
| `0x06` | 1 byte | Radio state; `01` is on |

- **The host checks for an answer to each setting.** *Observed*
  - Echoing every frame unchanged gave "configured and powered up". That a real device answers this way: *Hardware*
  - With no echoes, the host reported mismatches for bandwidth, TX power, spreading factor and radio state, and aborted. It didn't name frequency or coding rate.
  - Whether a real device reports what it actually set, such as a rounded frequency: *Hardware*
- `0x06 01` turns the radio on, so a real device transmits only after it. The capture's pty never transmits. *Inferred*

### Packets

- **The host sends each packet as one frame with command `0x00`.** *Observed* for 167-byte announces and 483-byte plain packets, each in one frame. That the frame holds the packet unchanged after the command byte is *Inferred:* the unescaped lengths match the packets' sizes, but the packets' own bytes weren't logged to compare.
- **The host didn't split a 483-byte packet,** larger than a LoRa frame (255 bytes). *Observed.* So the firmware must split, *Inferred*. How it splits, and the airtime that costs: *Hardware.* `kouneli-sim` and the radio limits (D53) must count that airtime once it's known.
- **The host takes a command `0x00` frame from the device as a received packet.** *Observed:* a replayed announce was taken, and the host learned a one-hop path through `RNodeInterface`. That a real device passes received packets this way: *Hardware*
- **Anything the device sends unprompted** (signal strength, channel load, errors, or a "ready" signal between packets): *Hardware*

## Decision

- Kouneli's RNode codec and driver follow the facts above.
- A driver may not turn a radio on (`0x06 01`) until the facts marked *Hardware* that bear on finding, configuring and transmitting are confirmed on a real device:
  - the detect answer;
  - what the device answers after each setting;
  - how it passes received packets;
  - how it splits large packets, and the airtime that costs;
  - any flow control.
- The codec, which does no I/O, can be written and fuzzed now, using these captures as known answers.

## Consequences

- **Hardware confirmation is a short session with the human.** Plug in an RNode, send the host's detect and query frames, record what comes back, then configure it while leaving the radio off. Nothing transmits (agent guide, rule 7).
- **Packet splitting stays unknown until hardware.** Spec §11's smaller single-frame size and the airtime limits (D53) depend on it.
- **No reference or firmware code was read or copied** (spec §4). If the license review later allows reading the firmware's description of the protocol, this ADR is checked against it.

## Not verified

- Every fact marked *Hardware*.
- Other firmware versions. The host may send other commands to newer or older devices.
- Settings this capture didn't use: other bandwidths, TX powers above 0 dBm, and the reference's airtime-limit options.
