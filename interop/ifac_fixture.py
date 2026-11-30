"""Turns `captures/ifac.jsonl` into the known answers kouneli-wire's access
code tests read (ADR 0017 decision 5, ADR 0004).

Kouneli's own code, standard library only. One line per captured frame:

    OUTCOME SENDER RECEIVER HEX

where SENDER and RECEIVER are each `SIZE:NAME:PASSPHRASE`, SIZE in bytes
(0 for an interface without a code) and `-` for a value not given. OUTCOME is
what the receiving reference was seen to do with the frame, from what it
received and its log lines, never from Kouneli's own reading of a code:

    accept      it took the frame
    invalid     dropped, the code didn't check
    missing     dropped, no flag on an interface with a code
    unexpected  dropped, the flag on an interface without a code

Usage: ifac_fixture.py CAPTURES OUT
"""

import json
import sys

# The size, in bytes, the reference gives a TCP interface with a code and no
# `ifac_size` (ADR 0004, observed).
TCP_DEFAULT = 16


def settings(flags):
    """`SIZE:NAME:PASSPHRASE` for a peer's access flags."""
    values = dict(zip(flags[::2], flags[1::2]))
    name = values.get("--network-name", "-")
    passphrase = values.get("--passphrase", "-")
    if name == "-" and passphrase == "-":
        return "0:-:-"
    bits = values.get("--ifac-size")
    size = int(bits) // 8 if bits else TCP_DEFAULT
    return f"{size}:{name}:{passphrase}"


def outcome(record, receiver_has_code, coded):
    """What the receiver was seen to do with a frame of this variation."""
    # With matching settings each side took the other's frames; with any
    # mismatch neither took anything (ADR 0004, observed).
    dropped = not record["a_heard"] and "error" in record["b_heard"]
    if not dropped:
        return "accept"
    if coded and not receiver_has_code:
        return "unexpected"
    if receiver_has_code and not coded:
        return "missing"
    return "invalid"


def main():
    captures, out = sys.argv[1], sys.argv[2]
    lines = [
        "# Known answers for interface access codes, from interop/captures/ifac.jsonl",
        "# (rns 1.6.0, ADR 0004). Written by interop/ifac_fixture.py: OUTCOME SENDER RECEIVER HEX.",
    ]
    with open(captures, encoding="utf-8") as records:
        for line in records:
            record = json.loads(line)
            a, b = settings(record["a_flags"]), settings(record["b_flags"])
            observed = {"logs": record["logs"]}
            for frame in record["frames"]:
                # The proxy's a2b is from its client, B, to the server, A.
                sender, receiver = (b, a) if frame["dir"] == "a2b" else (a, b)
                coded = int(frame["hex"][:2], 16) & 0x80 != 0
                result = outcome(record, not receiver.startswith("0:"), coded)
                if result != "accept":
                    expected = {
                        "invalid": "Invalid IFAC",
                        "missing": "Missing IFAC flag",
                        "unexpected": "IFAC flag set",
                    }[result]
                    assert any(expected in log for log in observed["logs"]), (record["variation"], result)
                lines.append(f"{result} {sender} {receiver} {frame['hex']}")
    with open(out, "w", encoding="utf-8") as fixture:
        fixture.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
