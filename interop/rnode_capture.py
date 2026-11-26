"""Captures what the pinned reference Reticulum writes to an RNode, or with
--kiss to a KISS TNC, over a pseudo-terminal, so Kouneli can learn each host
protocol from behaviour (spec §4, decision register D54, ADR 0015). No radio
is involved.

Kouneli's own code. It uses only the reference's public API and its documented
config options. It writes its own config: one RNodeInterface or
KISSInterface on a pty this script opens, no shared instance and no
transport, so the reference reaches nothing else.

The script plays the device. Every byte the reference writes is logged, in
hex with a timestamp, to CAPTURE as JSON lines ("from": "host"). It answers
only as REPLIES says: a JSON list of rules, each

    {"after": HEX, "send": HEX}

which writes `send` each time `after` appears in what the host writes, so
the answers repeat when the host reconnects. What it writes is logged too
("from": "device"). Each log line is one read from the pty, not one frame:
reframe on 0xC0 to read it. The reference's own log goes to
CONFIG_DIR/logfile, and CONFIG_DIR must be new or empty.

Once up, the reference announces a destination of its own ANNOUNCES times, a
second apart, so its data frames show too. With PLAIN_BYTES, each round also
broadcasts a plain packet carrying that many random bytes.

Usage: rnode_capture.py [OPTIONS] CONFIG_DIR CAPTURE [REPLIES] [SECONDS]
       [ANNOUNCES] [PLAIN_BYTES]

Options, before the arguments:
  --kiss              a KISSInterface instead of an RNodeInterface, with the
                      TNC settings in KISS below, at 9,600 baud
  --flow-control      with --kiss, turn on the reference's flow control
  --callsign=CALL     with --kiss, the callsign it identifies with
  --id-interval=SECS  with --callsign, how often it identifies, in whole
                      seconds
"""

import json
import os
import select
import sys
import threading
import time
import tty

import RNS

# A channel inside spec §7's EU 10% band, at 0 dBm. Nothing transmits: the
# port is a pty.
RADIO = (
    "    frequency = 869525000\n"
    "    bandwidth = 125000\n"
    "    txpower = 0\n"
    "    spreadingfactor = 8\n"
    "    codingrate = 5\n"
)


# A KISS TNC's settings, none the reference's default, so each byte shows the
# setting was applied: TX delay 300 ms, tail 30 ms and slot time 40 ms (in
# 10 ms units: 0x1E, 0x03 and 0x04), and persistence 100 (0x64). Nothing
# transmits: the port is a pty.
KISS = (
    "    speed = 9600\n"
    "    databits = 8\n"
    "    parity = none\n"
    "    stopbits = 1\n"
    "    preamble = 300\n"
    "    txtail = 30\n"
    "    persistence = 100\n"
    "    slottime = 40\n"
)


def interface_section(port, options):
    """The config's one interface: an RNode, or a KISS TNC with `options`."""
    if not options.get("kiss"):
        return "    type = RNodeInterface\n    enabled = yes\n" f"    port = {port}\n" + RADIO
    section = "    type = KISSInterface\n    enabled = yes\n" f"    port = {port}\n" + KISS
    flow = "yes" if options.get("flow-control") else "no"
    section += f"    flow_control = {flow}\n"
    if "callsign" in options:
        section += f"    id_callsign = {options['callsign']}\n"
    if "id-interval" in options:
        section += f"    id_interval = {options['id-interval']}\n"
    return section


FLAGS = ("kiss", "flow-control")
VALUED = ("callsign", "id-interval")


def take_options(argv):
    """Splits --options from the positional arguments, and checks them before
    anything is written: flags take no value, the others a non-empty one."""
    options, rest = {}, []
    for arg in argv:
        if not arg.startswith("--"):
            rest.append(arg)
            continue
        name, equals, value = arg[2:].partition("=")
        if name in FLAGS and not equals:
            options[name] = True
        elif name in VALUED and value:
            options[name] = value
        else:
            sys.exit(f"can't take {arg}\n\n{__doc__}")
    for name in ("flow-control", "callsign", "id-interval"):
        if name in options and "kiss" not in options:
            sys.exit(f"--{name} needs --kiss")
    if "id-interval" in options:
        if "callsign" not in options:
            sys.exit("--id-interval needs --callsign")
        interval = options["id-interval"]
        if not (interval.isascii() and interval.isdecimal()) or int(interval) == 0:
            sys.exit("--id-interval takes a whole number of seconds")
    callsign = options.get("callsign", "")
    if not all(c.isascii() and (c.isalnum() or c == "-") for c in callsign):
        sys.exit("--callsign takes letters, digits and '-' only")
    return options, rest


def write_config(config_dir, port, options):
    # A new directory only, so a real Reticulum config is never overwritten.
    if os.path.exists(config_dir) and os.listdir(config_dir):
        sys.exit(f"{config_dir} exists and isn't empty; give a new directory")
    os.makedirs(config_dir, exist_ok=True)
    with open(os.path.join(config_dir, "config"), "w", encoding="utf-8") as config:
        config.write(
            "[reticulum]\n"
            "  enable_transport = No\n"
            "  share_instance = No\n"
            "  panic_on_interface_error = No\n"
            "\n"
            "[logging]\n"
            "  loglevel = 7\n"
            "\n"
            "[interfaces]\n"
            "  [[Radio]]\n" + interface_section(port, options)
        )


class Device:
    """The pty's master side: logs what the host writes and answers by rule."""

    def __init__(self, master, capture, replies):
        self.master = master
        self.capture = capture
        self.rules = [(bytes.fromhex(r["after"]), bytes.fromhex(r["send"])) for r in replies]
        # Where each rule's search resumes in `heard`: past its last match.
        self.resume = [0] * len(self.rules)
        self.heard = b""
        self.start = time.monotonic()

    def log(self, side, data):
        line = {"t": round(time.monotonic() - self.start, 4), "from": side, "hex": data.hex()}
        self.capture.write(json.dumps(line) + "\n")
        self.capture.flush()

    def run(self):
        while True:
            ready, _, _ = select.select([self.master], [], [], 0.05)
            if not ready:
                continue
            try:
                data = os.read(self.master, 4096)
            except OSError:
                return
            if not data:
                return
            self.log("host", data)
            self.heard += data
            self.answer()

    def answer(self):
        for i, (after, send) in enumerate(self.rules):
            while (found := self.heard.find(after, self.resume[i])) >= 0:
                self.resume[i] = found + len(after)
                os.write(self.master, send)
                self.log("device", send)


def main():
    options, args = take_options(sys.argv[1:])
    if len(args) < 2:
        sys.exit(__doc__)
    config_dir, capture_path = args[0], args[1]
    replies = []
    if len(args) > 2 and args[2]:
        with open(args[2], encoding="utf-8") as f:
            replies = json.load(f)
    seconds = float(args[3]) if len(args) > 3 else 20.0
    announces = int(args[4]) if len(args) > 4 else 0
    plain_bytes = int(args[5]) if len(args) > 5 else 0

    master, slave = os.openpty()
    # Raw, so the line discipline neither echoes nor translates bytes.
    tty.setraw(slave)
    tty.setraw(master)
    port = os.ttyname(slave)
    write_config(config_dir, port, options)

    capture = open(capture_path, "w", encoding="utf-8")
    device = Device(master, capture, replies)
    threading.Thread(target=device.run, daemon=True).start()

    # End the capture after SECONDS, whatever the reference is doing. It runs
    # on the main thread, which it needs for its signal handlers, and logs to
    # CONFIG_DIR/logfile.
    def stop():
        time.sleep(seconds)
        capture.close()
        os._exit(0)

    threading.Thread(target=stop, daemon=True).start()
    RNS.Reticulum(configdir=config_dir, logdest=RNS.LOG_FILE)
    # Announce a destination of its own every second, so data frames cross.
    # Each announce has fresh random bytes, so some carry 0xC0 or 0xDB.
    destination = None
    if announces:
        destination = RNS.Destination(
            RNS.Identity(), RNS.Destination.IN, RNS.Destination.SINGLE, "ami", "capture"
        )
    plain = RNS.Destination(None, RNS.Destination.OUT, RNS.Destination.PLAIN, "ami", "capture")
    for _ in range(announces):
        destination.announce()
        if plain_bytes:
            RNS.Packet(plain, os.urandom(plain_bytes)).send()
        time.sleep(1)
    while True:
        time.sleep(1)


if __name__ == "__main__":
    main()
